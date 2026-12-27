//! A generator that is a WebAssembly module.
//!
//! The module runs in an interpreter, whose limits are counts of its own: of bytes, of
//! instructions, and of calls. So whether one is met, like all else that a module gives,
//! is the same on every machine.

use std::fmt;

use wasmi::errors::{ErrorKind, InstantiationError, LimiterError, MemoryError, TableError};
use wasmi::{
    CompilationMode, Config, Engine, Error, ExternType, FuncType, Instance, ResourceLimiter, Store,
    TrapCode, TypedFunc, ValType,
};

// A memory may ask to be 4 GiB. Where a `usize` does not hold that, the interpreter tells
// the module that it has no more, and does not ask the limiter, which would end the call.
#[cfg(not(target_pointer_width = "64"))]
compile_error!("a host runs generators the same on every machine, and has to be of 64 bits");

/// The most memory that one call of a generator may have, in bytes: its linear memory,
/// and its tables at [`TABLE_ELEMENT_BYTES`] an element.
pub const MAX_MEMORY: usize = 256 << 20;

/// What an element of a table counts for against [`MAX_MEMORY`].
pub const TABLE_ELEMENT_BYTES: usize = 16;

/// The most that one call of a generator may do, in the interpreter's fuel: about one for
/// each instruction, and one for each 64 bytes copied or filled. A loop that never ends
/// meets this in some seconds.
pub const MAX_FUEL: u64 = 10_000_000_000;

/// How deep a generator's functions may call each other. A tree of `borzoi-print` may be
/// 1024 deep, and reading or writing one is some calls a level.
const MAX_CALLS: usize = 1 << 16;

/// How long the locals of those calls may be together, in bytes.
const MAX_LOCALS: usize = 16 << 20;

/// A WebAssembly module that is a generator: one that has the exports of
/// `docs/generator-protocol.md`, and imports nothing.
#[derive(Debug)]
pub struct Module(wasmi::Module);

/// Why some bytes are not a [`Module`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotAGenerator {
    /// They are no WebAssembly module, or one that needs more of WebAssembly than the
    /// host has.
    NoModule(String),
    /// It imports something. A generator is given all that it has in its input.
    Import {
        /// The module it imports from.
        module: String,
        /// The name there.
        name: String,
    },
    /// It has no export of this name.
    NoExport(&'static str),
    /// Its export of this name is something else.
    WrongExport {
        /// The name.
        name: &'static str,
        /// What it is.
        is: String,
        /// What it must be.
        must_be: &'static str,
    },
}

/// Why a call of a generator gave nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stopped {
    /// It needed more memory than [`MAX_MEMORY`].
    Memory,
    /// It was not finished after [`MAX_FUEL`].
    Fuel,
    /// It trapped, for this reason: one of a fixed list, as what the interpreter says
    /// may name things by a number that is another each time.
    Trap(&'static str),
    /// What `allocate` or `step`, this one, gave is not in its memory.
    Outside {
        /// The function's name.
        function: &'static str,
        /// Where it said that the bytes are.
        at: u32,
        /// How many.
        len: u32,
    },
}

impl fmt::Display for NotAGenerator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NotAGenerator::NoModule(why) => write!(f, "no WebAssembly module: {why}"),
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
            Stopped::Memory => write!(f, "it needs more memory than {MAX_MEMORY} bytes"),
            Stopped::Fuel => f.write_str("it has used all the fuel that a call is given"),
            Stopped::Trap(why) => write!(f, "it trapped: {why}"),
            Stopped::Outside { function, at, len } => write!(
                f,
                "its {function:?} gave {len} bytes at {at}, which are not in its memory"
            ),
        }
    }
}

impl std::error::Error for Stopped {}

const MEMORY: &str = "memory";
const ALLOCATE: &str = "allocate";
const STEP: &str = "step";

impl Module {
    /// The module that `bytes` are.
    ///
    /// # Errors
    ///
    /// If they are no module, or it is not one that a host can call.
    pub fn load(bytes: &[u8]) -> Result<Module, NotAGenerator> {
        let mut config = Config::default();
        config
            .consume_fuel(true)
            // Translating a function when it is first called would take fuel from that
            // call, so that a call's would depend on the ones before it.
            .compilation_mode(CompilationMode::Eager)
            .set_max_recursion_depth(MAX_CALLS)
            .set_max_stack_height(MAX_LOCALS);
        let module = wasmi::Module::new(&Engine::new(&config), bytes)
            .map_err(|error| NotAGenerator::NoModule(error.to_string()))?;
        if let Some(import) = module.imports().next() {
            return Err(NotAGenerator::Import {
                module: import.module().to_owned(),
                name: import.name().to_owned(),
            });
        }
        let export = |name, must_be, fits: fn(&ExternType) -> bool| match module.get_export(name) {
            None => Err(NotAGenerator::NoExport(name)),
            Some(ty) if fits(&ty) => Ok(()),
            Some(ty) => Err(NotAGenerator::WrongExport {
                name,
                is: said(&ty),
                must_be,
            }),
        };
        export(MEMORY, "a memory", |ty| ty.memory().is_some())?;
        export(ALLOCATE, "a function (i32) -> (i32)", |ty| {
            is_function(ty, &[ValType::I32], ValType::I32)
        })?;
        export(STEP, "a function (i32, i32) -> (i64)", |ty| {
            is_function(ty, &[ValType::I32, ValType::I32], ValType::I64)
        })?;
        Ok(Module(module))
    }

    /// What the generator gives for `input`. Each call is of a new instance of the module,
    /// so nothing is kept from one to the next.
    ///
    /// # Errors
    ///
    /// If it gives nothing.
    pub fn step(&self, input: &[u8]) -> Result<Vec<u8>, Stopped> {
        self.stepped(MAX_FUEL, input)
    }

    /// [`Module::step`], with `fuel` in place of [`MAX_FUEL`].
    ///
    /// # Errors
    ///
    /// If it gives nothing.
    #[cfg(feature = "test-support")]
    pub fn step_within(&self, fuel: u64, input: &[u8]) -> Result<Vec<u8>, Stopped> {
        self.stepped(fuel, input)
    }

    fn stepped(&self, fuel: u64, input: &[u8]) -> Result<Vec<u8>, Stopped> {
        let mut store = Store::new(self.0.engine(), Used::default());
        store.limiter(|used| used);
        store.set_fuel(fuel).expect("the engine takes fuel");
        self.call(&mut store, input)
            .map_err(|failure| match failure {
                Failure::Stopped(why) => why,
                Failure::Error(_) if store.data().refused => Stopped::Memory,
                Failure::Error(error) => match trap(error.kind()) {
                    Some(TrapCode::OutOfFuel) => Stopped::Fuel,
                    Some(trap) => Stopped::Trap(trap.trap_message()),
                    None => Stopped::Trap("the interpreter could not run it"),
                },
            })
    }

    fn call(&self, store: &mut Store<Used>, input: &[u8]) -> Result<Vec<u8>, Failure> {
        let len = u32::try_from(input.len()).map_err(|_| Failure::Stopped(Stopped::Memory))?;
        let instance = Instance::new(&mut *store, &self.0, &[])?;
        let memory = instance
            .get_memory(&*store, MEMORY)
            .expect("it was looked for");
        let allocate: TypedFunc<u32, u32> = instance.get_typed_func(&*store, ALLOCATE)?;
        let step: TypedFunc<(u32, u32), u64> = instance.get_typed_func(&*store, STEP)?;

        let at = allocate.call(&mut *store, len)?;
        memory
            .write(&mut *store, at as usize, input)
            .map_err(|_| outside(ALLOCATE, at, len))?;
        let output = step.call(&mut *store, (at, len))?;
        let (at, len) = ((output >> 32) as u32, output as u32);
        let from = at as usize;
        let output = memory.data(&*store).get(from..from + len as usize);
        Ok(output.ok_or_else(|| outside(STEP, at, len))?.to_vec())
    }
}

/// The trap that `error` is. An element segment that is not in its table is one in the
/// specification.
fn trap(error: &ErrorKind) -> Option<TrapCode> {
    match error {
        ErrorKind::Instantiation(InstantiationError::ElementSegmentDoesNotFit { .. }) => {
            Some(TrapCode::TableOutOfBounds)
        }
        error => error.as_trap_code(),
    }
}

fn outside(function: &'static str, at: u32, len: u32) -> Failure {
    Failure::Stopped(Stopped::Outside { function, at, len })
}

fn is_function(ty: &ExternType, params: &[ValType], result: ValType) -> bool {
    ty.func()
        .is_some_and(|ty| ty.params() == params && ty.results() == [result])
}

fn said(ty: &ExternType) -> String {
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

/// How much of [`MAX_MEMORY`] a call has.
#[derive(Default)]
struct Used {
    bytes: usize,
    /// Whether it was refused more.
    refused: bool,
}

impl Used {
    /// Answers something of `current` bytes that is to be `desired`, and that says itself
    /// it is never to be more than `maximum`.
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

    /// An error, and not `Ok(false)`, which the module would be told of and could answer
    /// by going on without.
    fn refuse<T>(&mut self) -> Result<T, LimiterError> {
        self.refused = true;
        Err(LimiterError::ResourceLimiterDeniedAllocation)
    }
}

impl ResourceLimiter for Used {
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

    // What `grow` allowed may fail for want of fuel, and the call then ends for that.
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

    // Each is counted by its size.
    fn tables(&self) -> usize {
        usize::MAX
    }

    fn memories(&self) -> usize {
        usize::MAX
    }
}
