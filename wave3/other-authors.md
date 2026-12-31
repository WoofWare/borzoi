# How right is borzoi on F# code by other people?

Nearly all the real code that we check against is by one author. Find out what happens on other people's. This is a measurement: nothing in the product changes, and nothing gets merged unless I say so.

Branch `claude/other-authors-study`, report `other-authors`. Push a first version of the report as soon as you have numbers for five projects, then update it.

1. Choose 15 to 25 open-source F# projects by different authors, that differ in kind: web (Giraffe, Falco, Oxpecker), data and maths, parsers (FParsec, Farkle), tools (Fantomas, FAKE, Paket), test libraries (Expecto, FsCheck, Unquote), compilers and games, some old code. Pin a commit for each. Look first at what the devshell's SDK can restore and build, and at which hosts you can reach. Leave out any that don't build, and say which. Only build projects that are well known, as building runs their code.
2. For each project, compare name resolution with F# as `resolve_real_project_diff` does (there is a skill, `resolve-real-project-diff`), and hover, go-to-definition and find-references as the whole-project check does (`crates/corpus-diff`).
3. Report: how many names are right, wrong and unanswered, per project; **every wrong answer reduced to a small program**, with its cause and the issue that covers it, if there is one; the reasons for giving no answer, ranked by how many names each costs; every file that F# accepts and our parser doesn't, or reads differently, reduced likewise; and any crash, hang or very slow request, with its time.
4. Say what you'd fix first, by how many real uses it would win back.

A crash or a wrong answer in ordinary code is the most valuable thing that you can find. When the report is in, wait for me.
