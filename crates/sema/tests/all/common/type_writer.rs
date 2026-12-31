//! Writes the F# types of a library's members from their compiled signatures,
//! as `fcs-dump`'s `library-members` writes F#'s own, for tests that compare
//! the two.
//!
//! A type that the signature doesn't say (a unit of measure, an anonymous
//! record) comes out as something F# never writes.

use borzoi_assembly::{ArgGroups, MethodLike, Primitive, TypeRef};

/// Writes the F# type of a module's value from its compiled signature, as
/// `fcs-dump` writes F#'s own (`renderTypeCanonical`).
#[derive(Default)]
pub struct TypeWriter {
    /// The type parameters seen so far, which are named in that order.
    parameters: Vec<u16>,
}

/// How tightly a type holds together, from a function's to a name's.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Binding {
    Function,
    Tuple,
    Name,
}

impl TypeWriter {
    pub fn write(&mut self, ty: &TypeRef, inside: Binding) -> String {
        let (text, binding) = match ty {
            TypeRef::Primitive(p) => (primitive(*p).to_string(), Binding::Name),
            TypeRef::Var { index, .. } => {
                let at = self
                    .parameters
                    .iter()
                    .position(|p| p == index)
                    .unwrap_or_else(|| {
                        self.parameters.push(*index);
                        self.parameters.len() - 1
                    });
                let letter = char::from(b'a' + u8::try_from(at).expect("few type parameters"));
                (format!("'{letter}"), Binding::Name)
            }
            TypeRef::Named {
                namespace,
                name,
                type_args,
                ..
            } => {
                let path = format!("{}.{}", namespace.join("."), name.replace('/', "."));
                match (path.as_str(), type_args.as_slice()) {
                    ("Microsoft.FSharp.Core.FSharpFunc", [from, to]) => {
                        let from = self.write(&from.ty, Binding::Tuple);
                        let to = self.write(&to.ty, Binding::Function);
                        (format!("{from} -> {to}"), Binding::Function)
                    }
                    ("System.Tuple", elements) => {
                        let elements: Vec<String> = elements
                            .iter()
                            .map(|e| self.write(&e.ty, Binding::Name))
                            .collect();
                        (elements.join(" * "), Binding::Tuple)
                    }
                    (path, []) => (path.to_string(), Binding::Name),
                    (path, args) => {
                        let args: Vec<String> = args
                            .iter()
                            .map(|a| self.write(&a.ty, Binding::Function))
                            .collect();
                        (format!("{path}<{}>", args.join(", ")), Binding::Name)
                    }
                }
            }
            TypeRef::Array { element, rank, .. } => {
                let element = self.write(&element.ty, Binding::Name);
                let commas = ",".repeat(usize::from(*rank) - 1);
                (format!("{element}[{commas}]"), Binding::Name)
            }
            other => (format!("{other:?}"), Binding::Name),
        };
        if binding < inside {
            format!("({text})")
        } else {
            text
        }
    }
}

fn primitive(p: Primitive) -> &'static str {
    match p {
        Primitive::Void => "Microsoft.FSharp.Core.Unit",
        Primitive::Bool => "System.Boolean",
        Primitive::Char => "System.Char",
        Primitive::I1 => "System.SByte",
        Primitive::U1 => "System.Byte",
        Primitive::I2 => "System.Int16",
        Primitive::U2 => "System.UInt16",
        Primitive::I4 => "System.Int32",
        Primitive::U4 => "System.UInt32",
        Primitive::I8 => "System.Int64",
        Primitive::U8 => "System.UInt64",
        Primitive::R4 => "System.Single",
        Primitive::R8 => "System.Double",
        Primitive::String => "System.String",
        Primitive::Object => "System.Object",
        Primitive::IntPtr => "System.IntPtr",
        Primitive::UIntPtr => "System.UIntPtr",
    }
}

/// The F# type of a module's value, or `None` where the reader doesn't know
/// how its arguments are grouped.
pub fn fsharp_type(m: &MethodLike) -> Option<String> {
    let ArgGroups::Read(groups) = &m.arg_groups else {
        return None;
    };
    let parameters: Vec<&TypeRef> = m.signature.parameters.iter().map(|p| &p.ty).collect();
    let split = groups.split(&parameters)?;
    let mut writer = TypeWriter::default();
    let mut out = String::new();
    if let Some(receiver) = split.receiver {
        out.push_str(&writer.write(receiver, Binding::Tuple));
        out.push_str(" -> ");
    }
    for group in split.groups {
        match group {
            [] => out.push_str("Microsoft.FSharp.Core.Unit"),
            [one] => out.push_str(&writer.write(one, Binding::Tuple)),
            many => {
                let many: Vec<String> = many
                    .iter()
                    .map(|ty| writer.write(ty, Binding::Name))
                    .collect();
                out.push_str(&many.join(" * "));
            }
        }
        out.push_str(" -> ");
    }
    out.push_str(&writer.write(&m.signature.return_type, Binding::Function));
    Some(out)
}
