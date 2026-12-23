use std::error::Error;

use borzoi::log_info;
use borzoi::server::{
    SERVER_STACK_BYTES, State, client_capabilities_from_initialize, server_capabilities,
    workspace_roots_from_init,
};
use lsp_server::Connection;
use lsp_types::InitializeParams;

#[cfg(unix)]
mod hostfxr_helper;

fn main() -> Result<(), Box<dyn Error + Send + Sync>> {
    // Re-run as the hostfxr helper (`hostfxr_helper`), the binary does that
    // alone and exits.
    #[cfg(unix)]
    hostfxr_helper::run_if_asked();
    // Before any thread exists to start a child: `borzoi_spawn` refuses to
    // start one where `SIGCHLD` is ignored, and a server started so would
    // otherwise start none.
    #[cfg(unix)]
    default_sigchld()?;
    // Held until the end of `main`; on drop it flushes buffered spans. A no-op
    // unless built with `--features otel`.
    let _telemetry = borzoi::telemetry::init();

    // Every request is answered on this one thread, and answering walks the
    // parsed tree recursively, so its stack is sized for the tallest tree the
    // parser returns rather than left to the platform's main-thread default.
    std::thread::Builder::new()
        .name("borzoi".into())
        .stack_size(SERVER_STACK_BYTES)
        .spawn(serve)?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Put `SIGCHLD` at its default disposition, without `SA_NOCLDWAIT`, so that
/// this process's exited children wait to be reaped, as `borzoi_spawn` needs:
/// `exec` keeps an ignored disposition, so a server can be started with one.
/// A blocked `SIGCHLD` is left blocked, as it changes no wait.
#[cfg(unix)]
fn default_sigchld() -> Result<(), Box<dyn Error + Send + Sync>> {
    // SAFETY: `sigaction` is handed an action, zeroed with its handler
    // `SIG_DFL`, no flags and its mask emptied, that outlives the call, and
    // no previous action to write.
    let set = unsafe {
        let mut default: libc::sigaction = std::mem::zeroed();
        default.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut default.sa_mask);
        libc::sigaction(libc::SIGCHLD, &default, std::ptr::null_mut())
    };
    if set != 0 {
        return Err(format!(
            "SIGCHLD cannot be put at its default disposition: {}",
            std::io::Error::last_os_error()
        )
        .into());
    }
    Ok(())
}

/// Initialise over stdio and run the request loop until the client exits.
fn serve() -> Result<(), Box<dyn Error + Send + Sync>> {
    // This binary is the hostfxr helper
    // (`borzoi::sdk_discovery::HostfxrHelper`); a server that cannot name it
    // does not start.
    let helper = std::env::current_exe()
        .map_err(|error| format!("no path to this binary, the hostfxr helper: {error}"))?;
    log_info!("starting on stdio");

    let (connection, io_threads) = Connection::stdio();

    let capabilities = serde_json::to_value(server_capabilities())?;

    let init_params = match connection.initialize(capabilities) {
        Ok(params) => params,
        Err(err) => {
            io_threads.join()?;
            return Err(err.into());
        }
    };
    let client_capabilities = client_capabilities_from_initialize(&init_params)?;
    let init_params: InitializeParams = serde_json::from_value(init_params)?;

    let mut state = State::new();
    // This binary, re-run, is the helper SDK discovery's host cross-check
    // (#1455) will ask the install's hostfxr in.
    state
        .workspace
        .ask_hostfxr_in(borzoi::sdk_host::HostfxrAsker::new(helper));
    // Opt the running server into the on-disk assembly-projection cache (a warm
    // restart then skips the parse+project of every referenced DLL). Disabled in
    // `State::new`, so tests and library embeddings stay off-disk; governed by
    // `BORZOI_LSP_CACHE_DIR` (empty = off) for read-only deployments.
    state
        .semantic
        .set_assembly_cache(borzoi::assembly_cache::AssemblyCache::from_env());
    // Roots for `workspace/diagnostic`. `rootUri` is deprecated in the protocol
    // but still the only signal some clients send, so we honour it as a
    // fallback.
    let roots = {
        #[allow(deprecated)]
        let root_uri = init_params.root_uri.as_ref();
        workspace_roots_from_init(init_params.workspace_folders.as_deref(), root_uri)
    };
    state.set_workspace_roots(roots);
    // Workspace-trust opt-in: on-demand `dotnet restore` for an assets-absent
    // project executes the project's MSBuild targets (arbitrary code), so it is
    // off unless the host sets `enableOnDemandRestore: true`. Without it, an
    // un-restored project degrades to single-file editing.
    let enable_on_demand_restore = init_params
        .initialization_options
        .as_ref()
        .and_then(|opts| opts.get("enableOnDemandRestore"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    state
        .semantic
        .set_on_demand_restore_enabled(enable_on_demand_restore);
    // Workspace-trust opt-in, separate from restore: reading a C#
    // `<ProjectReference>` through the C# sidecar runs a design-time build of
    // the referenced project, which executes its MSBuild targets and loads its
    // analyzers and source generators, so only a host that trusts the
    // workspace should set `enableCSharpProjectReferences: true`. Without it,
    // each C# reference is unread and the project's assembly env is marked
    // incomplete.
    let enable_csharp_project_references = init_params
        .initialization_options
        .as_ref()
        .and_then(|opts| opts.get("enableCSharpProjectReferences"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    state
        .semantic
        .set_csharp_project_references_enabled(enable_csharp_project_references);
    state.set_client_capabilities(client_capabilities);

    // The loop reads the connection through a thread of its own
    // (`borzoi::inbox::forward`), which takes each message as `lsp-server`
    // decodes it, so a burst is waiting for the loop to coalesce and a
    // notification sent while a request runs is counted at once.
    borzoi::server::run(connection, state)?;
    io_threads.join()?;

    log_info!("shut down cleanly");
    Ok(())
}
