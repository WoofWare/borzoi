module A
let inline biggest (source: 'T list) = List.max source : 'T when 'T : comparison
