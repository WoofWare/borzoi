//! Gives a doc comment to each `let` and `use` in an expression of a tree.
//!
//! An expression can be anywhere in a file, and the tree's constructors check what holds it. So this
//! changes the file's wire ([`super::wire`]) and reads it back, which needs no code for each form.

use std::any::Any;

use borzoi_print::doc::DocComment;
use borzoi_print::tree::{Expr, FileContents, ImplFile, ModuleDecl, Pat};
use borzoi_print::version::Version;
use borzoi_print_wire::{File, read, write};

use super::typed::pat_names;
use super::wire::schema::{SCHEMA, Shape, Ty, Value, decode_file, value};

/// `file` with the comments that `give` gives to its local bindings, in the order that they are
/// printed. The argument is the names that F# documents: those of a `let`, and none of a `use`.
///
/// Returns `None`, without calling `give`, if the file is nested deeper than a wire can be.
pub fn documented<V: Version>(
    file: &ImplFile<V>,
    give: &mut dyn FnMut(Vec<String>) -> Option<DocComment>,
) -> Option<ImplFile<V>> {
    let bytes = write(file).ok()?;
    let mut wire = decode_file(&bytes).expect("a file of the grammar");
    let Value::Record(fields) = &wire else {
        unreachable!("a file is a record")
    };
    let language = fields[0].clone();
    let mut locals = Locals::<V> {
        language,
        give,
        version: std::marker::PhantomData,
    };
    locals.visit(&mut wire, &Ty::Name("File".to_owned()), false);
    Some(tree(&wire))
}

/// The tree of a file at `V`.
fn tree<V: Version>(wire: &Value) -> ImplFile<V> {
    let file: Box<dyn Any> = match read(&wire.encoded()).expect("the same tree") {
        File::V4_6(f) => Box::new(f),
        File::V4_7(f) => Box::new(f),
        File::V5_0(f) => Box::new(f),
        File::V6_0(f) => Box::new(f),
        File::V7_0(f) => Box::new(f),
        File::V8_0(f) => Box::new(f),
        File::V9_0(f) => Box::new(f),
        File::V10_0(f) => Box::new(f),
        File::V11_0(f) => Box::new(f),
        File::Preview(f) => Box::new(f),
    };
    *file.downcast().expect("the same version")
}

struct Locals<'a, V: Version> {
    language: Value,
    give: &'a mut dyn FnMut(Vec<String>) -> Option<DocComment>,
    version: std::marker::PhantomData<V>,
}

impl<V: Version> Locals<'_, V> {
    /// Visits each local binding in `value`. `is_local` says whether `value`, if it is a binding, is
    /// one.
    fn visit(&mut self, value: &mut Value, ty: &Ty, is_local: bool) {
        match (value, ty) {
            (Value::Option(Some(value)), Ty::Option(ty)) => self.visit(value, ty, is_local),
            (Value::List(values), Ty::List(ty, _)) => {
                values.iter_mut().for_each(|v| self.visit(v, ty, is_local));
            }
            (value, Ty::Name(name)) => {
                let Some(def) = SCHEMA.def(name) else { return };
                let (fields, values, holds_locals) = match (&def.shape, value) {
                    (Shape::Record(fields), Value::Record(values)) => {
                        if name == "Binding" && is_local {
                            let names = self.names_of_head(&values[3]);
                            values[0] = self.doc(names);
                        }
                        (fields, values, false)
                    }
                    (Shape::Union(variants), Value::Variant(tag, values)) => {
                        let variant = &variants[*tag];
                        let path = (name.as_str(), variant.name.as_str());
                        if path == ("CompItem", "Use") {
                            // F# doesn't document the name.
                            values[0] = self.doc(Vec::new());
                        }
                        let holds_locals = match path {
                            ("Expr", "LetIn") | ("CompItem", "Let") => true,
                            ("LetBindings", _) => is_local,
                            _ => false,
                        };
                        (&variant.fields, values, holds_locals)
                    }
                    (shape, value) => panic!("{value:?} is no {shape:?}"),
                };
                for (value, field) in values.iter_mut().zip(fields) {
                    self.visit(value, &field.ty, holds_locals);
                }
            }
            _ => {}
        }
    }

    fn doc(&mut self, names: Vec<String>) -> Value {
        let doc = (self.give)(names).map(|doc| {
            let (tag, text) = match doc {
                DocComment::Text(text) => (0, text.as_str().to_owned()),
                DocComment::Xml(xml) => (1, xml.as_str().to_owned()),
            };
            let text = Value::Record(vec![Value::Text(text)]);
            Box::new(Value::Variant(tag, vec![text]))
        });
        Value::Option(doc)
    }

    /// The names that a `BindingHead` binds.
    fn names_of_head(&self, head: &Value) -> Vec<String> {
        let Value::Variant(tag, fields) = head else {
            unreachable!("a head is a variant")
        };
        match (tag, fields.as_slice()) {
            // `Name` and `Function`.
            (0, [_, _, name]) | (1, [_, name, _]) => vec![text(name)],
            (2, [pat]) => {
                let mut names = Vec::new();
                pat_names(&self.pat(pat), &mut names);
                names
            }
            _ => unreachable!("no other head: {head:?}"),
        }
    }

    /// The tree of a pattern, from a file that has it in a `match`.
    fn pat(&self, pat: &Value) -> Pat<V> {
        let mut decls = value(
            "FileContents",
            "(AnonModule [(Expr (Match Null [{Wildcard - Null}]))])",
        );
        let mut at = &mut decls;
        // `decls`, its one declaration, `expr`, `clauses`, its one clause, and `pat`.
        for step in [0, 0, 0, 1, 0, 0] {
            let (Value::Variant(_, values) | Value::List(values) | Value::Record(values)) = at
            else {
                unreachable!("the file above")
            };
            at = &mut values[step];
        }
        *at = pat.clone();
        let file = tree::<V>(&Value::Record(vec![
            self.language.clone(),
            Value::Record(vec![Value::List(Vec::new()), decls]),
        ]));
        let FileContents::AnonModule(decls) = file.contents else {
            unreachable!("the file above")
        };
        let [ModuleDecl::Expr(Expr::Match { clauses, .. })] = decls.decls() else {
            unreachable!("the file above")
        };
        clauses.as_slice()[0].pat.pat().clone()
    }
}

/// The only text in `value`.
fn text(value: &Value) -> String {
    match value {
        Value::Text(text) => text.clone(),
        Value::Record(values) | Value::Variant(_, values) if values.len() == 1 => text(&values[0]),
        other => panic!("no text: {other:?}"),
    }
}
