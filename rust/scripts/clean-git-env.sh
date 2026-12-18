#!/bin/sh
# Run a command with every GIT_* variable removed. Git hooks export GIT_DIR, GIT_INDEX_FILE and
# friends; a test that shells out to `git` in a temp repo would otherwise act on the real
# repository (12/18: a pre-push `cargo test` set core.bare=true and committed into ~/repos/captain-ide).
for v in $(env | sed -n 's/^\(GIT_[A-Za-z0-9_]*\)=.*/\1/p'); do
  unset "$v"
done
exec "$@"
