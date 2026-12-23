module M
type System.String with
    = static member (<@ @>) (a: string) = 0L
    static member ( <@@  @@> ) (a: string) = 0L
let mid = 1
let a1 = System.String.op_Quotation("a")
let a2 = System.String.op_QuotationUntyped("a")
