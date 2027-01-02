use borzoi_generator_author::{Given, Stop};
use borzoi_print::names::{EntityName, EntityPath, Ident, ValueName};
use borzoi_print::tree::{
    Binding, BindingHead, Const, Expr, FileContents, ImplFile, LetBindings, ModuleBindings,
    ModuleBody, ModuleDecl, ModuleDecls, NamedModule,
};
use borzoi_print::vec::Vec1;
use borzoi_print::version::V11_0;
use borzoi_syntax_wire::v11::ParsedInput;

fn generate(given: &Given) -> Result<ImplFile<V11_0>, Stop> {
    let tree = given.syntax_tree("source")?;
    let ParsedInput::ImplFile(file) = tree.root() else {
        return Err(Stop::Refuse("expected an implementation file".into()));
    };
    let count = file.modules().count() as u64;
    let head = BindingHead::Name {
        name: ValueName::Ident(Ident::new("sectionCount").unwrap()),
        access: None,
        is_mutable: false,
    };
    let value = Expr::Const(Const::UInt64(count));
    let binding = Binding::new(vec![], false, head, value).unwrap();
    let group = ModuleBindings::new(LetBindings::NonRec(Box::new(binding))).unwrap();
    let declarations = ModuleDecls::new(vec![ModuleDecl::Let(group)]).unwrap();
    let name = EntityName::new(Ident::new("Generated").unwrap()).unwrap();
    let contents = FileContents::NamedModule(NamedModule {
        doc: None,
        attributes: vec![],
        access: None,
        name: EntityPath(Vec1::new(name, vec![])),
        body: ModuleBody::NonRec(declarations),
    });
    // Or `ImplFile { nowarn, contents }`, to turn warnings off in the file.
    Ok(contents.into())
}

pub fn step(input: &[u8]) -> Vec<u8> {
    borzoi_generator_author::step(input, generate)
}

borzoi_generator_author::export!();
