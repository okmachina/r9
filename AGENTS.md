r9 is a cross-platform Plan9-inspired OS written in Rust.

The architectures supported are: aarch64, x86-64 and riscv64.

The project must be free of errors and warnings at all times, including those from check and clippy, and for all supported architectures.  All tests must pass.

## Translating Plan 9's C

For a subsystem that already exists in Plan 9's C, start from a
c2rust translation of the original, then clean it up into r9's
Rust. See `C2RUST.md` for the setup, the translation process,
and the cleanup, in that order. Do not commit c2rust's output
verbatim.

## CI and tests

- Add or update regression tests in the same PR as a behaviour change.
  Run those tests in GitHub Actions on pull requests. Local results or a
  successful build do not replace a green CI test run.
- Run the QEMU boot smoke test for every supported architecture in CI.
  Exercise changes to boot or userspace behaviour in the affected guest,
  not only in a host unit test.
- When bringing up a serial shell on any architecture, add the QEMU
  shell test in the same PR. It must wait for the prompt, send a command,
  verify its output, and check that the prompt returns. Keep earlier boot
  checks; a kernel banner or syscall probe is not a shell test.
- Verify the relevant GitHub Actions checks on the latest PR commit
  before calling it ready. Report any missing, skipped, or failing
  checks explicitly.

## Commands
- Build:
  - aarch64: `cargo xtask dist --arch aarch64`
  - riscv64: `cargo xtask dist --arch riscv64`
  - x86-64: `cargo xtask dist --arch x86-64`
- Check:
  - `cargo xtask dist`
- Clippy:
  - aarch64: `cargo xtask clippy --arch aarch64`
  - riscv64: `cargo xtask clippy --arch riscv64`
  - x86-64: `cargo xtask clippy --arch x86-64`
- Test:
  - `cargo xtask test`
