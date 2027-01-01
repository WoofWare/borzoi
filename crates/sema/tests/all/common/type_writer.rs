//! Writes the F# types of a library's members from their compiled signatures,
//! as `fcs-dump`'s `library-members` writes F#'s own, for tests that compare
//! the two.
//!
//! A type that the signature doesn't say (a unit of measure, an anonymous
//! record) comes out as something F# never writes.

use borzoi_assembly::{ArgGroups, MethodLike, Parameter, Primitive, TypeRef};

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
    /// The type of a parameter. `&` stands for `byref` and `outref` (see
    /// [`outref_as_byref`]).
    fn write_parameter(&mut self, p: &Parameter, inside: Binding) -> String {
        if p.is_readonly_ref {
            let ty = self.write(&p.ty, Binding::Function);
            format!("byref<{ty}, Microsoft.FSharp.Core.ByRefKinds.In>")
        } else if p.is_byref {
            format!("{}&", self.write(&p.ty, Binding::Name))
        } else {
            self.write(&p.ty, inside)
        }
    }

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
                let name = name.replace('/', ".");
                let path: Vec<&str> = namespace
                    .iter()
                    .map(String::as_str)
                    .chain([&*name])
                    .collect();
                let path = path.join(".");
                let elements = tuple_elements(ty);
                match (path.as_str(), type_args.as_slice()) {
                    ("System.Tuple", _) if elements.len() > 1 => {
                        let elements: Vec<String> = elements
                            .into_iter()
                            .map(|e| self.write(e, Binding::Name))
                            .collect();
                        (elements.join(" * "), Binding::Tuple)
                    }
                    ("System.ValueTuple", _) if elements.len() > 1 => {
                        let elements: Vec<String> = elements
                            .into_iter()
                            .map(|e| self.write(e, Binding::Name))
                            .collect();
                        (format!("struct ({})", elements.join(" * ")), Binding::Name)
                    }
                    ("Microsoft.FSharp.Core.FSharpFunc", [from, to]) => {
                        let from = self.write(&from.ty, Binding::Tuple);
                        let to = self.write(&to.ty, Binding::Function);
                        (format!("{from} -> {to}"), Binding::Function)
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

/// `ty`, as `fcs-dump` writes it, with each `outref` written as a `byref`. The
/// compiled signature of an `outref<'T>` is that of an `[<Out>] x: byref<'T>`.
pub fn outref_as_byref(ty: &str) -> String {
    const START: &str = "byref<";
    const END: &str = ", Microsoft.FSharp.Core.ByRefKinds.Out>";
    let Some((before, after)) = ty.split_once(END) else {
        return ty.to_string();
    };
    // No reference is inside another, so the nearest start is its own.
    let (before, referent) = before.rsplit_once(START).expect("an outref has a start");
    let mut depth = 0;
    let mut is_grouped = true;
    for (at, c) in referent.char_indices() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' if referent[..at].ends_with('-') => is_grouped &= depth > 0,
            '>' | ')' | ']' => depth -= 1,
            '*' => is_grouped &= depth > 0,
            _ => {}
        }
    }
    let referent = if is_grouped {
        referent.to_string()
    } else {
        format!("({referent})")
    };
    format!("{before}{referent}&{}", outref_as_byref(after))
}

/// The elements of the F# tuple that `ty` compiles from, or none if F# has no
/// tuple for it (`System.Tuple<int>`). The eighth argument of a longer one is a
/// tuple of the rest.
fn tuple_elements(ty: &TypeRef) -> Vec<&TypeRef> {
    fn collect<'a>(ty: &'a TypeRef, family: &str, out: &mut Vec<&'a TypeRef>) -> bool {
        let TypeRef::Named {
            namespace,
            name,
            type_args,
            ..
        } = ty
        else {
            return false;
        };
        if namespace.iter().ne(["System"]) || name != family {
            return false;
        }
        let (own, rest) = type_args.split_at(type_args.len().min(7));
        out.extend(own.iter().map(|a| &a.ty));
        rest.iter().all(|rest| collect(&rest.ty, family, out))
    }
    ["Tuple", "ValueTuple"]
        .into_iter()
        .find_map(|family| {
            let mut out = Vec::new();
            (collect(ty, family, &mut out) && out.len() > 1).then_some(out)
        })
        .unwrap_or_default()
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
    let parameters: Vec<&Parameter> = m.signature.parameters.iter().collect();
    let split = groups.split(&parameters)?;
    let mut writer = TypeWriter::default();
    let mut out = String::new();
    if let Some(receiver) = split.receiver {
        out.push_str(&writer.write_parameter(receiver, Binding::Tuple));
        out.push_str(" -> ");
    }
    for group in split.groups {
        match group {
            [] => out.push_str("Microsoft.FSharp.Core.Unit"),
            [one] => out.push_str(&writer.write_parameter(one, Binding::Tuple)),
            many => {
                let many: Vec<String> = many
                    .iter()
                    .map(|p| writer.write_parameter(p, Binding::Name))
                    .collect();
                out.push_str(&many.join(" * "));
            }
        }
        out.push_str(" -> ");
    }
    out.push_str(&writer.write(&m.signature.return_type, Binding::Function));
    Some(out)
}
