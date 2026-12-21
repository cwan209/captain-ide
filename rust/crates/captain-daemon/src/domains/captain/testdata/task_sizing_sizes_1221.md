## Simple: one task, run it now

All of these hold:
- one worker can do it in one session;
- the scope is clear: you could write its acceptance criteria now;
- nothing needs splitting, ordering or a design decision first.

Examples: a small fix, a test PR, renaming something, a doc update.

Do: `capi task new "<title>" --phase approved --brief "<what>" --acceptance "<how we know>"`,
then `capi run start <id>`.

## Complex: plan first

Any of these holds:
- several parts, or an order between parts;
- open design questions the person should weigh in on;
- more than one area of the code, or more than a day of work.

