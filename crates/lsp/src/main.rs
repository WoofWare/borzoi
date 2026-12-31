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
    // A helper subprocess only answers the SDK query and exits.
    #[cfg(unix)]
    hostfxr_helper::run_if_asked();
    // Before any thread starts, so that every thread inherits the block:
    // children lead process groups of their own, so a Ctrl-C or a signal to
    // the client's group doesn't reach them, and these signals now end them
    // first.
    #[cfg(unix)]
    borzoi_spawn::end_every_tree_on_signals()?;
    // Held until the end of `main`; on drop it flushes buffered spans. A no-op
    // unless built with `--features otel`.
    let _telemetry = borzoi::telemetry::init();

    // Every request is answered on this one thread, and answering walks the
    // parsed tree recursively, so its stack is sized for the tallest tree the
    // parser returns rather than left to the platform's main-thread default.
    let served = std::thread::Builder::new()
        .name("borzoi".into())
        .stack_size(SERVER_STACK_BYTES)
        .spawn(serve)?
        .join();
    // The client's `exit`, a closed pipe, a failure or a panic: whatever
    // child is still running (a restore on another thread) goes with us.
    borzoi_spawn::end_every_tree();
    served.unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// Initialise over stdio and run the request loop until the client exits.
fn serve() -> Result<(), Box<dyn Error + Send + Sync>> {
    // This binary is the hostfxr helper
    // (`borzoi::sdk_discovery::HostfxrHelper`); a server that cannot name it
    // does not start.
    let helper = std::env::current_exe().map_err(|error| {
        format!("could not locate the borzoi executable to run the hostfxr helper: {error}")
    })?;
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
    state.apply_initialization_options(init_params.initialization_options.as_ref());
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
