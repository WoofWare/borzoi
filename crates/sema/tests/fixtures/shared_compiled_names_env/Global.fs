/// A module without a namespace, as is its type.
module Helpers

type Person = { Name: string }

[<CompiledName("Greet")>]
let greetPerson (p: Person) = p.Name

[<CompiledName("Greet")>]
let greetName (name: string) = name
