#!/bin/sh
# The real pinned crossbeam deque requires std. Apply the restricted-std
# opt-in only to its three crates on the r9 target; do not imply that
# scheduling, worker threads or parallel collection have been ported.
set -eu
compiler=$1
shift
name=
target=
previous=
for arg do
    case "$previous" in
        --crate-name) name=$arg ;;
        --target) target=$arg ;;
    esac
    previous=$arg
done
case "$target:$name" in
    *aarch64-unknown-r9.json:crossbeam_deque|*aarch64-unknown-r9.json:crossbeam_epoch|*aarch64-unknown-r9.json:crossbeam_utils)
        exec "$compiler" "$@" '-Zcrate-attr=feature(restricted_std)' ;;
esac
exec "$compiler" "$@"
