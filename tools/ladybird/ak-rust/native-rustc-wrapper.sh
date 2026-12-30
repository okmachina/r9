#!/bin/sh
# Exact pinned crates that require std for their existing APIs. Apply
# the restricted-std opt-in only to these crates on the r9 target; this
# does not imply full std, networking or worker-thread support.
set -eu
compiler=$1
shift
name=
target=
previous=
std_feature=
alloc_feature=
logging_feature=
for arg do
    case "$previous" in
        --crate-name) name=$arg ;;
        --target) target=$arg ;;
        --cfg)
            case "$arg" in
                'feature="std"') std_feature=1 ;;
                'feature="alloc"') alloc_feature=1 ;;
                'feature="logging"') logging_feature=1 ;;
            esac
            ;;
    esac
    previous=$arg
done
case "$target:$name" in
    *aarch64-unknown-r9.json:foldhash)
        # These dependencies are also built no_std for the independent
        # syntax/Unicode fixture. Opt in only for their std-enabled graph.
        if [ "$std_feature" = 1 ]; then
            exec "$compiler" "$@" '-Zcrate-attr=feature(restricted_std)'
        fi
        ;;
    *aarch64-unknown-r9.json:icu_provider)
        # In the pinned dev profile ICU's alloc/no-logging debug module
        # explicitly imports std (even without its Cargo std feature).
        # The standalone Unicode graph uses the logging feature instead.
        if [ "$std_feature" = 1 ] || { [ "$alloc_feature" = 1 ] && [ "$logging_feature" != 1 ]; }; then
            exec "$compiler" "$@" '-Zcrate-attr=feature(restricted_std)'
        fi
        ;;
esac
case "$target:$name" in
    *aarch64-unknown-r9.json:crossbeam_deque|*aarch64-unknown-r9.json:crossbeam_epoch|*aarch64-unknown-r9.json:crossbeam_utils|\
    *aarch64-unknown-r9.json:alloc_stdlib|*aarch64-unknown-r9.json:brotli_decompressor|*aarch64-unknown-r9.json:brotli|\
    *aarch64-unknown-r9.json:flate2|*aarch64-unknown-r9.json:zlib_rs|\
    *aarch64-unknown-r9.json:png|*aarch64-unknown-r9.json:crc32fast|*aarch64-unknown-r9.json:fdeflate|*aarch64-unknown-r9.json:simd_adler32)
        exec "$compiler" "$@" '-Zcrate-attr=feature(restricted_std)' ;;
esac
exec "$compiler" "$@"
