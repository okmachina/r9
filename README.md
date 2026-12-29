# r9

[Plan 9](https://plan9.io/plan9/) in Rust

R9 is a reimplementation of the plan9 kernel in Rust. It is
not only inspired by but in many ways derived from the original
[Plan 9](https://plan9.io/plan9/) source code.

## Building

We use `cargo` and the `xtask` pattern to build the kernel.

To build r9 for x86_64, we assume you have cloned the git repository
somewhere convenient. Then simply change into the top-level
directory and, `cargo xtask build --arch x86-64`.

To build for aarch64, run `cargo xtask build --arch aarch64` (Currently only Raspberry Pi 3 is supported).

There are other useful `xtask` subcommands; run
`cargo xtask help` to see what is available.

Right now, r9 is not self-hosting.

## Runtime Dependencies

`cargo xtask dist`, which `cargo xtask qemu` depends on, requires `llvm-objcopy`.
This is expected to live in the rust toolchain path. You can install by running:

```
rustup component add llvm-tools
```

If you get `No such file or directory (os error 2)` messages,
then install `llvm` separate from the rust toolchain and set:

```
OBJCOPY=$(which llvm-objcopy) cargo xtask qemukvm
```

If `No such file or directory (os error 2)` messages persist,
check to ensure `qemu` or `qemu-kvm` is installed and the
`qemu-system-x86_64` binary is in your path (or `qemu-system-aarch64` in the case of aarch64).

## Running on Qemu

R9 can be run using qemu for the various supported architectures:

| Arch              | Platform          | Commandline                                    |
| ----------------- | ----------------- | ---------------------------------------------- |
| aarch64           | raspi4b (default) | cargo xtask qemu --arch aarch64 --verbose      |
| x86-64            | q35               | cargo xtask qemu --arch x86-64 --verbose       |
| x86-64 (with kvm) | q35               | cargo xtask qemu --arch x86-64 --kvm --verbose |
| riscv             | virt              | cargo xtask qemu --arch riscv64 --verbose      |

## Boot smoke tests

Run `cargo xtask smoke --arch x86-64` to boot the kernel and check its
serial console in CI or locally. The test checks a context switch and a
return from the breakpoint trap. This is a kernel boot check, not a
userspace smoke test. On aarch64, `cargo xtask smoke --arch aarch64
--semihosting` exercises the kernel's user programs and console shell.


For real Ethernet networking, use QEMU **11.2.0** (the `raspi4b`
GENET model) and run:

```sh
cargo xtask smoke --arch aarch64 --semihosting --network-smoke --verbose
```

The separate network CI lane builds a checksum-pinned QEMU and attaches
its user-mode network. It checks ten raw kernel UDP packets over GENET
and ten further requests from a guest userspace program using
`/net/udp/clone`, `ctl` and `data` via the native libc helper. Both
sequences must reach the external UDP echo peer on host loopback
port 15353. A separate external TCP fixture on port 18080 must receive
a 1600-byte native /net stream and return the transformed stream and EOF.
Ordinary shell smoke keeps the in-guest loopback DNS/HTTP fixture.
The network lane also runs the guest's mounted `/net/dns` service against
a deterministic external DNS peer on port 15354 (the explicit
`ndbdns <resolver> <port>` test option retains default port 53),
then navigates a tab to `http://external.r9.test:18081/` through native
`/net/tcp` and verifies the fetched body, title, event and history. The
host checks both DNS queries and the HTTP request. This is a tab-filesystem
and native transport MVP with a minimal HTTP/text engine, not a port of
the actual Ladybird rendering engine.
The opt-in external medium uses static 10.0.2.15 and an ARP-resolved
10.0.2.2 peer. It supports connected UDP and bounded client TCP only.
TCP uses conservative one-segment-in-flight retransmission and bounded
receive resequencing; no general route, DHCP, internet-ready TCP, zero
window persist, ICMP error propagation, full FIN retransmission/TIME_WAIT,
external listeners or physical-hardware validation yet. Ordinary boots
do not enable this test interface.

## Running on Real Hardware™️

R9 has been run on the following hardware to a greater or lesser degree:

- Raspberry Pi 4 (Gets as far as printing 'r9' via the miniuart)

### Raspberry Pi, Netboot

Assuming you can set up a TFTP server (good luck, it's incredibly fiddly, but for what it's worth, dnsmasq can work occasionally), and assuming the location of your netboot directory, you can build and copy the binary using the following command:

```
cargo xtask dist --arch aarch64 --verbose && cp target/aarch64-unknown-none-elf/debug/aarch64-qemu.gz ../netboot/kernel8.img
```

This copies a compressed binary, which should be much faster to copy across the network.

The Raspberry Pi firmware loads `config.txt` before the kernel. Here we can set which UART to use, amongst other things. The following contents will set up to use the miniuart:

```
enable_uart=1
core_freq_min=500
```
