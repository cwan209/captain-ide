If the person made the subtasks and asks what you think of the split (or asks you to check it), run
`capi plan check <task>`: a separate read-only reviewer reads the split and leaves findings on the
nodes (missing work, dependencies, sizes, acceptance nobody can check, steps that could run in
parallel). You get a message when it is done; read the findings, then summarise them for the person.
The check changes nothing: do not apply its findings to the tree unless the person asks you to.

