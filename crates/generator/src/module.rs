//! Run WebAssembly generators with predictable limits on memory and work.
//!
//! The interpreter counts bytes, instructions and nested calls. A slower
//! machine can take longer to run a generator without changing the result.

use std::fmt;

use crate::VERSION;
use crate::migrate::{self, STEPS};
use wasmi::errors::{ErrorKind, InstantiationError, LimiterError, MemoryError, TableError};
use wasmi::{
    CompilationMode, Config, Engine, Error, ExternType, FuncType, Instance, ResourceLimiter, Store,
    TrapCode, TypedFunc, ValType,
};

// A WebAssembly module can request 4 GiB. On a 32-bit host that size
// overflows usize, so the interpreter would let the module recover from
// the failed allocation before our memory limit could stop the call.
#[cfg(not(target_pointer_width = "64"))]
compile_error!("running WebAssembly generators requires a 64-bit host");

/// Memory limit in bytes for one call. It covers the module's linear
/// memories and its tables, counting [`TABLE_ELEMENT_BYTES`] per table entry.
pub const MAX_MEMORY: usize = 256 << 20;

/// Number of bytes each table entry counts towards [`MAX_MEMORY`].
pub const TABLE_ELEMENT_BYTES: usize = 16;

/// Fuel available for one call to [`Module::step`]. The interpreter charges
/// roughly one unit per instruction and one per 64 bytes copied or filled.
/// Even an infinite loop eventually runs out of fuel.
pub const MAX_FUEL: u64 = 10_000_000_000;

// A borzoi-print tree can be 1024 levels deep. Reading or writing it
// can take several nested calls per level.
const MAX_CALLS: usize = 1 << 16;

/// Total stack space in bytes for the interpreter's local values.
const MAX_LOCALS: usize = 16 << 20;

/// The start of the name of the export that says which version of the protocol a
/// module uses. The rest is the version, as in `doggerel_protocol_1`.
pub const VERSION_EXPORT: &str = "doggerel_protocol_";

/// A WebAssembly generator. Load the module once with [`Module::load`],
/// then pass `|input| module.step(input)` to [`run`](crate::run).
#[derive(Debug)]
pub struct Module {
    module: wasmi::Module,
    /// The version of the protocol that the module was built for.
    version: u32,
}

/// Why [`Module::load`] couldn't load a generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAGenerator {
    /// The module is invalid or uses an unsupported WebAssembly feature.
    /// The string contains the interpreter's explanation.
    NoModule(String),
    /// The module doesn't say which version of the protocol it uses. Generators
    /// for Doggerel 0.1 didn't.
    NoVersion,
    /// The module says that it uses several versions of the protocol.
    SeveralVersions(Vec<u64>),
    /// The module uses this version of the protocol, which is newer than [`VERSION`].
    TooNew(u64),
    /// The generator tried to import an external item. Generators must
    /// receive everything they need through their input.
    Import {
        /// The module providing the import.
        module: String,
        /// The name of the imported item.
        name: String,
    },
    /// The module is missing the named export.
    NoExport(&'static str),
    /// An export has the wrong type.
    WrongExport {
        /// The name of the export.
        name: &'static str,
        /// The type the module exports.
        is: String,
        /// The type the generator protocol requires.
        must_be: &'static str,
    },
}

/// A failure during a call to [`Module::step`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    /// The host couldn't allocate memory or the call exceeded [`MAX_MEMORY`].
    Memory,
    /// The call ran out of fuel.
    Fuel,
    /// WebAssembly execution stopped with the given trap message.
    Trap(&'static str),
    /// The module returned a byte range outside its exported memory.
    Outside {
        /// The function that returned the range (`allocate` or `step`).
        function: &'static str,
        /// Starting byte offset in the module's memory.
        at: u32,
        /// Requested or returned length in bytes.
        len: u32,
    },
    /// The generator was built for an older version of the protocol, and a message
    /// has no equivalent in one of the versions between the two.
    Untranslatable {
        /// Which message (`input` or `output`).
        message: &'static str,
        /// The version that the message is of.
        from: u32,
        /// The version that has no equivalent.
        to: u32,
        /// What has no equivalent.
        why: String,
    },
}

impl fmt::Display for NotAGenerator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotAGenerator::NoModule(why) => write!(f, "cannot load WebAssembly module: {why}"),
            NotAGenerator::NoVersion => write!(
                f,
                "the module does not say which version of Doggerel's protocol it uses (it \
                 exports no \"{VERSION_EXPORT}{VERSION}\"). If it was built for Doggerel 0.1, \
                 update the package that it comes from, or build it again"
            ),
            NotAGenerator::SeveralVersions(versions) => write!(
                f,
                "the module says that it uses several versions of Doggerel's protocol: \
                 {versions:?}"
            ),
            NotAGenerator::TooNew(version) => write!(
                f,
                "the module uses version {version} of Doggerel's protocol, and this version of \
                 Doggerel only knows versions up to {VERSION}. Upgrade Doggerel to use it"
            ),
            NotAGenerator::Import { module, name } => write!(
                f,
                "the module imports {name:?} from {module:?}, and a generator imports nothing"
            ),
            NotAGenerator::NoExport(name) => write!(f, "the module does not export {name:?}"),
            NotAGenerator::WrongExport { name, is, must_be } => {
                write!(f, "the module's export {name:?} is {is}, not {must_be}")
            }
        }
    }
}

impl std::error::Error for NotAGenerator {}

impl fmt::Display for Stopped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Stopped::Memory => write!(
                f,
                "memory allocation failed (limit of {MAX_MEMORY} bytes per call)"
            ),
            Stopped::Fuel => f.write_str("the WebAssembly call ran out of fuel"),
            Stopped::Trap(why) => write!(f, "WebAssembly trap: {why}"),
            Stopped::Outside { function, at, len } => write!(
                f,
                "{function:?} returned a range outside the module's memory \
                 ({len} bytes starting at offset {at})"
            ),
            Stopped::Untranslatable {
                message,
                from,
                to,
                why,
            } => write!(
                f,
                "its {message} cannot be translated from version {from} of the protocol to \
                 version {to}: {why}"
            ),
        }
    }
}

impl std::error::Error for Stopped {}

const MEMORY: &str = "memory";
const ALLOCATE: &str = "allocate";
const STEP: &str = "step";

impl Module {
    /// Loads a generator from a binary WebAssembly module. The module must
    /// export `memory` and two functions, `allocate(i32) -> i32` and
    /// `step(i32, i32) -> i64`, and say which version of the protocol it uses. See `docs/generator-protocol.md` for the
    /// calling convention.
    ///
    /// # Errors
    ///
    /// Returns [`NotAGenerator`] for invalid or unsupported WebAssembly, a
    /// version that this host doesn't know, any import, or a missing or
    /// incorrectly typed export.
    pub fn load(bytes: &[u8]) -> Result<Module, NotAGenerator> {
        let mut config = Config::default();
        config
            .consume_fuel(true)
            // Translate every function now. Otherwise its first call would
            // pay for translation and could run out of fuel on an input
            // that succeeds on later calls.
            .compilation_mode(CompilationMode::Eager)
            .set_max_recursion_depth(MAX_CALLS)
            .set_max_stack_height(MAX_LOCALS);
        let module = wasmi::Module::new(&Engine::new(&config), bytes)
            .map_err(|error| NotAGenerator::NoModule(error.to_string()))?;
        // Look at the version first. A newer one may have other rules for the rest.
        let version = version_of(&module)?;
        if let Some(import) = module.imports().next() {
            return Err(NotAGenerator::Import {
                module: import.module().to_owned(),
                name: import.name().to_owned(),
            });
        }
        let check_export =
            |name, must_be, fits: fn(&ExternType) -> bool| match module.get_export(name) {
                None => Err(NotAGenerator::NoExport(name)),
                Some(ty) if fits(&ty) => Ok(()),
                Some(ty) => Err(NotAGenerator::WrongExport {
                    name,
                    is: describe_export(&ty),
                    must_be,
                }),
            };
        check_export(MEMORY, "a memory", |ty| ty.memory().is_some())?;
        check_export(ALLOCATE, "a function (i32) -> (i32)", |ty| {
            matches_signature(ty, &[ValType::I32], ValType::I32)
        })?;
        check_export(STEP, "a function (i32, i32) -> (i64)", |ty| {
            matches_signature(ty, &[ValType::I32, ValType::I32], ValType::I64)
        })?;
        Ok(Module { module, version })
    }

    /// Passes the input bytes to a fresh instance of the generator and
    /// returns the output bytes. The module keeps no state between calls.
    ///
    /// Both are messages of the newest version of the protocol. If the generator
    /// was built for an older one, this translates between the two.
    ///
    /// Use [`run`](crate::run) to handle requests and validate the output.
    ///
    /// # Errors
    ///
    /// Returns [`Stopped`] if the call runs out of memory or fuel, traps,
    /// or returns an invalid memory range.
    pub fn step(&self, input: &[u8]) -> Result<Vec<u8>, Stopped> {
        self.step_with_fuel(MAX_FUEL, input)
    }

    /// Runs one step with a custom fuel budget. Tests can use a small
    /// budget to exercise [`Stopped::Fuel`] quickly.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Module::step`], with `fuel` in place of
    /// [`MAX_FUEL`].
    #[cfg(feature = "test-support")]
    pub fn step_within(&self, fuel: u64, input: &[u8]) -> Result<Vec<u8>, Stopped> {
        self.step_with_fuel(fuel, input)
    }

    fn step_with_fuel(&self, fuel: u64, input: &[u8]) -> Result<Vec<u8>, Stopped> {
        let steps = &STEPS[self.version as usize - 1..];
        migrate::call(self.version, steps, input, |input| {
            self.step_of_its_version(fuel, input)
        })
    }

    fn step_of_its_version(&self, fuel: u64, input: &[u8]) -> Result<Vec<u8>, Stopped> {
        let mut store = Store::new(self.module.engine(), MemoryUsage::default());
        store.limiter(|used| used);
        store.set_fuel(fuel).expect("the engine takes fuel");
        self.call(&mut store, input)
            .map_err(|failure| match failure {
                Failure::Stopped(why) => why,
                Failure::Error(_) if store.data().refused => Stopped::Memory,
                // Some interpreter errors include identifiers that change
                // between calls. Report the stable trap message instead.
                Failure::Error(error) => match trap_code(error.kind()) {
                    Some(TrapCode::OutOfFuel) => Stopped::Fuel,
                    Some(trap) => Stopped::Trap(trap.trap_message()),
                    None => Stopped::Trap("the interpreter could not run it"),
                },
            })
    }

    fn call(&self, store: &mut Store<MemoryUsage>, input: &[u8]) -> Result<Vec<u8>, Failure> {
        let len = u32::try_from(input.len()).map_err(|_| Failure::Stopped(Stopped::Memory))?;
        let instance = Instance::new(&mut *store, &self.module, &[])?;
        let memory = instance
            .get_memory(&*store, MEMORY)
            .expect("Module::load checked the memory export");
        let allocate: TypedFunc<u32, u32> = instance.get_typed_func(&*store, ALLOCATE)?;
        let step: TypedFunc<(u32, u32), u64> = instance.get_typed_func(&*store, STEP)?;

        let at = allocate.call(&mut *store, len)?;
        memory
            .write(&mut *store, at as usize, input)
            .map_err(|_| invalid_range(ALLOCATE, at, len))?;
        let output = step.call(&mut *store, (at, len))?;
        // The generator packs the output address into the high 32 bits
        // and its length into the low 32 bits.
        let (at, len) = ((output >> 32) as u32, output as u32);
        let from = at as usize;
        let output = memory.data(&*store).get(from..from + len as usize);
        Ok(output.ok_or_else(|| invalid_range(STEP, at, len))?.to_vec())
    }
}

/// Finds the version of the protocol that a module says it uses.
fn version_of(module: &wasmi::Module) -> Result<u32, NotAGenerator> {
    let versions = module.exports().filter_map(|export| {
        let written = export.name().strip_prefix(VERSION_EXPORT)?;
        let version: u64 = written.parse().ok()?;
        // A version has only one spelling, so `01` and `+1` aren't versions.
        (version > 0 && version.to_string() == written).then_some(version)
    });
    let versions: Vec<u64> = versions.collect();
    match versions[..] {
        [] => Err(NotAGenerator::NoVersion),
        [version] => match u32::try_from(version) {
            Ok(version) if version <= VERSION => Ok(version),
            _ => Err(NotAGenerator::TooNew(version)),
        },
        _ => Err(NotAGenerator::SeveralVersions(versions)),
    }
}

fn trap_code(error: &ErrorKind) -> Option<TrapCode> {
    match error {
        // WebAssembly treats a segment that overflows its table during
        // initialisation as a trap. Wasmi reports an instantiation error.
        ErrorKind::Instantiation(InstantiationError::ElementSegmentDoesNotFit { .. }) => {
            Some(TrapCode::TableOutOfBounds)
        }
        error => error.as_trap_code(),
    }
}

fn invalid_range(function: &'static str, at: u32, len: u32) -> Failure {
    Failure::Stopped(Stopped::Outside { function, at, len })
}

fn matches_signature(ty: &ExternType, params: &[ValType], result: ValType) -> bool {
    ty.func()
        .is_some_and(|ty| ty.params() == params && ty.results() == [result])
}

fn describe_export(ty: &ExternType) -> String {
    let list = |types: &[ValType]| {
        let types: Vec<_> = types
            .iter()
            .map(|ty| format!("{ty:?}").to_lowercase())
            .collect();
        types.join(", ")
    };
    let function = |ty: &FuncType| {
        format!(
            "a function ({}) -> ({})",
            list(ty.params()),
            list(ty.results())
        )
    };
    match ty {
        ExternType::Func(ty) => function(ty),
        ExternType::Global(_) => "a global".to_owned(),
        ExternType::Table(_) => "a table".to_owned(),
        ExternType::Memory(_) => "a memory".to_owned(),
    }
}

enum Failure {
    Stopped(Stopped),
    Error(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        Failure::Error(error)
    }
}

/// Memory charged to a single call, including table entries.
#[derive(Default)]
struct MemoryUsage {
    bytes: usize,
    /// The host denied an allocation and must stop the call.
    refused: bool,
}

impl MemoryUsage {
    /// Charges the increase from `current` to `desired` bytes. Returns
    /// `Ok(false)` if the request exceeds the module's own maximum and
    /// an error if it exceeds the host's limit for the whole call.
    fn grow(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        if maximum.is_some_and(|maximum| desired > maximum) {
            return Ok(false);
        }
        let bytes = self.bytes.saturating_add(desired.saturating_sub(current));
        if bytes > MAX_MEMORY {
            return self.refuse();
        }
        self.bytes = bytes;
        Ok(true)
    }

    fn refuse<T>(&mut self) -> Result<T, LimiterError> {
        // Returning Ok(false) would let the module handle the failed
        // allocation and continue. Exceeding the host's limit ends the call.
        self.refused = true;
        Err(LimiterError::ResourceLimiterDeniedAllocation)
    }
}

impl ResourceLimiter for MemoryUsage {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        self.grow(current, desired, maximum)
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        let bytes = |elements: usize| elements.saturating_mul(TABLE_ELEMENT_BYTES);
        self.grow(bytes(current), bytes(desired), maximum.map(bytes))
    }

    // Even after we approve an allocation, the interpreter can run out
    // of fuel. Preserve that error for both memory and table growth.
    fn memory_grow_failed(&mut self, why: &MemoryError) -> Result<(), LimiterError> {
        match why {
            MemoryError::OutOfFuel { .. } => Ok(()),
            _ => self.refuse(),
        }
    }

    fn table_grow_failed(&mut self, why: &TableError) -> Result<(), LimiterError> {
        match why {
            TableError::OutOfFuel { .. } => Ok(()),
            _ => self.refuse(),
        }
    }

    fn instances(&self) -> usize {
        1
    }

    // We limit the combined size of memories and tables, so we don't
    // need a separate limit on their number.
    fn tables(&self) -> usize {
        usize::MAX
    }

    fn memories(&self) -> usize {
        usize::MAX
    }
}
