/// A module without a namespace, as is its type.
module Helpers

open System.ComponentModel

type Person = { Name: string }

[<CompiledName("Greet")>]
[<Description("greetPerson")>]
let greetPerson (p: Person) = p.Name

[<CompiledName("Greet")>]
[<Description("greetName")>]
let greetName (name: string) = name
