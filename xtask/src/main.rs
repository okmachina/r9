use crate::config::Configuration;
use config::{apply_to_build_step, apply_to_clippy_step, apply_to_qemu_step};
use std::{
    env, fmt,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{self, Command, Stdio},
    str::FromStr,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use target_lexicon::Triple;

mod config;

type DynError = Box<dyn std::error::Error>;
type Result<T> = std::result::Result<T, DynError>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Profile {
    Debug,
    Release,
}

impl Profile {
    fn from(matches: &clap::ArgMatches) -> Self {
        if matches.get_flag("release") { Profile::Release } else { Profile::Debug }
    }

    fn dir(&self) -> &'static str {
        match self {
            Profile::Debug => "debug",
            Profile::Release => "release",
        }
    }
}

impl fmt::Display for Profile {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, clap::ValueEnum)]
enum Arch {
    Aarch64,
    Riscv64,
    X86_64,
}

impl Arch {
    fn from(matches: &clap::ArgMatches) -> Self {
        *matches.get_one::<Arch>("arch").unwrap_or(&Arch::X86_64)
    }

    fn qemu_system(&self) -> String {
        env_or(
            "QEMU",
            match self {
                Arch::Aarch64 => "qemu-system-aarch64",
                Arch::Riscv64 => "qemu-system-riscv64",
                Arch::X86_64 => "qemu-system-x86_64",
            },
        )
    }

    fn target(&self) -> String {
        env_or("TARGET", format!("{}-unknown-none-elf", self.to_string().to_lowercase()).as_str())
    }
}

impl fmt::Display for Arch {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

struct RustupState {
    installed_targets: Vec<Triple>,
    curr_toolchain: String,
}

impl RustupState {
    /// Runs rustup command to get a list of all installed toolchains.
    /// Also caches the current toolchain.
    fn new() -> Self {
        Self {
            installed_targets: Self::installed_rustup_targets().unwrap(),
            curr_toolchain: env::var("RUSTUP_TOOLCHAIN").unwrap(),
        }
    }

    /// Call `rustup target list --installed` to get all installed target triples
    fn installed_rustup_targets() -> Result<Vec<Triple>> {
        let output =
            Command::new("rustup").arg("target").arg("list").arg("--installed").output()?;
        if !output.status.success() {
            return Err(String::from_utf8(output.stdout.clone())?.into());
        }

        Ok(String::from_utf8(output.stdout.clone())?.lines().flat_map(Triple::from_str).collect())
    }

    /// For the given arch, return a compatible toolchain triple that is
    /// installed and can be used by cargo check.  It will prefer the default
    /// toolchain if it's a match, otherwise it will look for the
    /// <arch-unknown-linux-gnu> toolchain.
    fn std_supported_target(&self, arch: &str) -> Option<&Triple> {
        let arch = Self::target_arch(arch);
        self.installed_targets.iter().filter(|&t| t.architecture.to_string() == arch).find(|&t| {
            self.curr_toolchain.ends_with(&t.to_string())
                || t.to_string() == arch.to_owned() + "-unknown-linux-gnu"
        })
    }

    /// Return the arch in a form compatible with the supported targets and toolchains
    fn target_arch(arch: &str) -> &str {
        match arch {
            "riscv64" => "riscv64gc",
            _ => arch,
        }
    }
}

mod network_peer;
mod riscv_smoke;
mod x86_smoke;

fn main() {
    let matches = clap::Command::new("xtask")
        .version("0.1.0")
        .author("The r9 Authors")
        .about("Build support for the r9 operating system")
        .arg_required_else_help(true)
        .subcommand(
            clap::Command::new("build").about("Builds r9").args(&[
                clap::arg!(--release "Build release version").conflicts_with("debug"),
                clap::arg!(--debug "Build debug version (default)").conflicts_with("release"),
                clap::arg!(--arch <arch> "Target architecture")
                    .value_parser(clap::builder::EnumValueParser::<Arch>::new()),
                clap::arg!(--config <name> "Configuration")
                    .value_parser(clap::builder::NonEmptyStringValueParser::new())
                    .default_value("default"),
                clap::arg!(--verbose "Print commands"),
                clap::arg!(--"input-smoke" "Build opt-in native x86-64 i8042 input witness"),
            ]),
        )
        .subcommand(
            clap::Command::new("expand").about("Expands r9 macros").args(&[
                clap::arg!(--release "Build release version").conflicts_with("debug"),
                clap::arg!(--debug "Build debug version (default)").conflicts_with("release"),
                clap::arg!(--arch <arch> "Target architecture")
                    .value_parser(clap::builder::EnumValueParser::<Arch>::new()),
                clap::arg!(--verbose "Print commands"),
            ]),
        )
        .subcommand(
            clap::Command::new("kasm").about("Emits r9 assembler").args(&[
                clap::arg!(--release "Build release version").conflicts_with("debug"),
                clap::arg!(--debug "Build debug version (default)").conflicts_with("release"),
                clap::arg!(--arch <arch> "Target architecture")
                    .value_parser(clap::builder::EnumValueParser::<Arch>::new()),
                clap::arg!(--verbose "Print commands"),
            ]),
        )
        .subcommand(
            clap::Command::new("dist").about("Builds a multibootable r9 image").args(&[
                clap::arg!(--release "Build a release version").conflicts_with("debug"),
                clap::arg!(--debug "Build a debug version").conflicts_with("release"),
                clap::arg!(--arch <arch> "Target architecture")
                    .value_parser(clap::builder::EnumValueParser::<Arch>::new()),
                clap::arg!(--config <name> "Configuration")
                    .value_parser(clap::builder::NonEmptyStringValueParser::new())
                    .default_value("default"),
                clap::arg!(--verbose "Print commands"),
                clap::arg!(--"input-smoke" "Build opt-in native x86-64 i8042 input witness"),
            ]),
        )
        .subcommand(clap::Command::new("test").about("Runs unit tests").args(&[
            clap::arg!(--release "Build a release version").conflicts_with("debug"),
            clap::arg!(--debug "Build a debug version").conflicts_with("release"),
            clap::arg!(--json "Output messages as json"),
            clap::arg!(--verbose "Print commands"),
        ]))
        .subcommand(
            clap::Command::new("clippy").about("Runs clippy").args(&[
                clap::arg!(--release "Build a release version").conflicts_with("debug"),
                clap::arg!(--debug "Build a debug version").conflicts_with("release"),
                clap::arg!(--arch <arch> "Target architecture")
                    .value_parser(clap::builder::EnumValueParser::<Arch>::new()),
                clap::arg!(--config <name> "Configuration")
                    .value_parser(clap::builder::NonEmptyStringValueParser::new())
                    .default_value("default"),
                clap::arg!(--verbose "Print commands"),
                clap::arg!(--semihosting "Lint the kernel with its semihosting feature, as smoke --semihosting builds it"),
                clap::arg!(--"network-smoke" "Lint opt-in GENET networking smoke"),
                clap::arg!(--"std-smoke" "Lint opt-in restricted Rust std guest"),
                clap::arg!(--"input-smoke" "Lint opt-in native x86-64 i8042 input witness"),
            ]),
        )
        .subcommand(clap::Command::new("check").about("Runs check").args(&[
            clap::arg!(--json "Output messages as json"),
            clap::arg!(--verbose "Print commands"),
        ]))
        .subcommand(
            clap::Command::new("qemu").about("Run r9 under QEMU").args(&[
                clap::arg!(--release "Build a release version").conflicts_with("debug"),
                clap::arg!(--debug "Build a debug version").conflicts_with("release"),
                clap::arg!(--arch <arch> "Target architecture")
                    .value_parser(clap::builder::EnumValueParser::<Arch>::new()),
                clap::arg!(--gdb "Wait for gdb connection on start"),
                clap::arg!(--"trace-interrupts" "Trace QEMU interrupts/exceptions (aarch64 only; high volume)"),
                clap::arg!(--kvm "Run with KVM"),
                clap::arg!(--config <name> "Configuration")
                    .value_parser(clap::builder::NonEmptyStringValueParser::new())
                    .default_value("default"),
                clap::arg!(--verbose "Print commands"),
                clap::arg!(--dump_dtb <file> "Dump the DTB from QEMU to a file")
                    .value_parser(clap::value_parser!(String)),
            ]),
        )
        .subcommand(
            clap::Command::new("smoke")
                .about("Boot r9 under QEMU and check the serial console")
                .args(&[
                    clap::arg!(--release "Build a release version").conflicts_with("debug"),
                    clap::arg!(--debug "Build a debug version").conflicts_with("release"),
                    clap::arg!(--arch <arch> "Target architecture")
                        .value_parser(clap::builder::EnumValueParser::<Arch>::new()),
                    clap::arg!(--config <name> "Configuration")
                        .value_parser(clap::builder::NonEmptyStringValueParser::new())
                        .default_value("default"),
                    clap::arg!(--verbose "Print commands and native smoke progress"),
                    clap::arg!(--"trace-interrupts" "Trace QEMU interrupts/exceptions (aarch64 only; high volume)"),
                    clap::arg!(--"network-smoke" "Exercise real GENET Ethernet and UDP (requires QEMU 11.2 and semihosting)"),
                    clap::arg!(--"std-smoke" "Run the opt-in restricted Rust std guest (requires aarch64 and semihosting)"),
                    clap::arg!(--"entropy-smoke" "Use QEMU bootloader-provided secure entropy (requires std-smoke)").requires("std-smoke"),
                    clap::arg!(--"std-smoke-both" "Build once; run unseeded and two independent seeded std guests")
                        .requires("std-smoke").conflicts_with("entropy-smoke"),
                    clap::arg!(
                        --semihosting "Build with QEMU semihosting, and take QEMU's exit status as the result.  The image this leaves in target/ is for QEMU only: on hardware, semihosting is an undefined instruction"
                    ),
                ]),
        )
        .subcommand(clap::Command::new("clean").about("Cargo clean"))
        .get_matches();

    if let Err(e) = match matches.subcommand() {
        Some(("build", m)) => BuildStep::new(m).run(),
        Some(("expand", m)) => ExpandStep::new(m).run(),
        Some(("kasm", m)) => KasmStep::new(m).run(),
        Some(("dist", m)) => {
            let s1 = BuildStep::new(m);
            let s2 = DistStep::new(m);
            s1.run().and_then(|_| s2.run())
        }
        Some(("test", m)) => TestStep::new(m).run(),
        Some(("clippy", m)) => ClippyStep::new(m).run(),
        Some(("check", m)) => CheckStep::new(m).run(),
        Some(("qemu", m)) => {
            let s1 = BuildStep::new(m);
            let s2 = DistStep::new(m);
            let s3 = QemuStep::new(m);
            s1.run().and_then(|_| s2.run()).and_then(|_| s3.run())
        }
        Some(("smoke", m)) => {
            let s1 = BuildStep::new(m);
            let s2 = DistStep::new(m);
            let s3 = SmokeStep::new(m);
            let both = m.get_flag("std-smoke-both");
            let seeded = s3.entropy_smoke;
            s3.validate().and_then(|_| s1.run()).and_then(|_| s2.run()).and_then(|_| {
                run_smoke_lanes(both, seeded, |entropy_smoke, shard| {
                    let mut step = SmokeStep::new(m);
                    step.entropy_smoke = entropy_smoke;
                    step.fetched_shard = shard;
                    if both {
                        println!(
                            "Native std smoke lane: {} ({shard:?})",
                            if entropy_smoke { "seeded" } else { "unseeded" }
                        );
                    }
                    step.run()
                })
            })
        }
        Some(("clean", _)) => CleanStep::new().run(),
        _ => Err("bad subcommand".into()),
    } {
        eprintln!("{e}");
        process::exit(1);
    }
}

fn env_or(var: &str, default: &str) -> String {
    let default = default.to_string();
    env::var(var).unwrap_or(default)
}

fn cargo() -> String {
    env_or("CARGO", "cargo")
}

fn objcopy() -> String {
    let toolchain = env_or("RUSTUP_TOOLCHAIN", "nightly-x86_64-unknown-none");
    let home = env_or("RUSTUP_HOME", "");
    let segments: Vec<&str> = toolchain.split('-').collect();

    // The toolchain dir is named `<channel>-<host triple>`, and the triple
    // has 3 or 4 dash-separated parts (aarch64-apple-darwin,
    // x86_64-unknown-linux-gnu), so try both lengths.  A name with fewer
    // parts, such as a bare channel, matches no dir and falls back to PATH.
    let llvm_objcopy = (3..=4)
        .find_map(|n| {
            let host = segments[segments.len().saturating_sub(n)..].join("-");
            let mut path = PathBuf::from(&home);
            path.push("toolchains");
            path.push(&toolchain);
            path.push("lib");
            path.push("rustlib");
            path.push(host);
            path.push("bin");
            path.push("llvm-objcopy");
            path.exists().then(|| path.into_os_string().into_string().unwrap())
        })
        .unwrap_or_else(|| "llvm-objcopy".to_string());

    env_or("OBJCOPY", &llvm_objcopy)
}

fn load_config(arch: Arch, matches: &clap::ArgMatches) -> Configuration {
    let default = "default".to_string();
    let config_file = matches.try_get_one("config").ok().flatten().unwrap_or(&default);
    Configuration::load(format!(
        "{}/{}/lib/config_{}.toml",
        workspace().display(),
        arch.to_string().to_lowercase(),
        config_file
    ))
}

fn verbose(matches: &clap::ArgMatches) -> bool {
    matches.get_flag("verbose")
}

/// Whether to build, lint or run with QEMU semihosting.  Only clippy and smoke
/// have the flag.
fn semihosting(matches: &clap::ArgMatches) -> bool {
    matches.try_get_one::<bool>("semihosting").ok().flatten().copied().unwrap_or(false)
}

fn network_smoke(matches: &clap::ArgMatches) -> bool {
    matches.try_get_one::<bool>("network-smoke").ok().flatten().copied().unwrap_or(false)
}

fn std_smoke(matches: &clap::ArgMatches) -> bool {
    matches.try_get_one::<bool>("std-smoke").ok().flatten().copied().unwrap_or(false)
}

fn input_smoke(matches: &clap::ArgMatches) -> bool {
    matches.try_get_one::<bool>("input-smoke").ok().flatten().copied().unwrap_or(false)
}

/// Build the guest with the isolated Rust std PAL; do not modify installed rust-src.
fn build_std_probe(lint: bool, verbose: bool) -> Result<PathBuf> {
    let mut cmd = Command::new("sh");
    cmd.arg(workspace().join("tools/rust-std/build-probe.sh"));
    if lint {
        cmd.arg("--lint");
    }
    if verbose {
        println!("Executing {cmd:?}");
    }
    if !annotated_status(&mut cmd)?.success() {
        return Err("build restricted std guest failed".into());
    }
    Ok(workspace().join("target/r9-std-probe/stdprobe"))
}

fn build_ipc_probe(user_bin: &Option<PathBuf>, std_probe: &Path, verbose: bool) -> Result<PathBuf> {
    let user_bin = user_bin.as_ref().ok_or("IPC guest requires aarch64 user binaries")?;
    let output = std_probe.with_file_name("stdipc");
    let cxx_build = workspace().join("target/cxxhello");
    // build_user and build_std_probe have just generated these inputs.
    // Pass them explicitly; a standalone invocation must not guess at a
    // previous checkout's build cache.
    let mut cmd = Command::new("python3");
    cmd.arg(workspace().join("tools/ladybird/ak-rust/build-ipc.py"))
        .arg("--cabi")
        .arg(user_bin.join("libr9_cabi.a"))
        .arg("--native-build-json")
        .arg(std_probe.with_file_name("native-rust-build.json"))
        .arg("--cxx-cache")
        .arg(cxx_build.join("CMakeCache.txt"))
        .arg("--ak-headers")
        .arg(cxx_build.join("generated"))
        .arg("--output")
        .arg(&output);
    if verbose {
        println!("Executing {cmd:?}");
    }
    if !annotated_status(&mut cmd)?.success() {
        return Err("build actual LibIPC data-wire guest failed".into());
    }
    Ok(output)
}

fn build_http_probe(std_probe: &Path, verbose: bool) -> Result<PathBuf> {
    let output = std_probe.with_file_name("stdhttp");
    let cxx_build = workspace().join("target/cxxhello");
    // build_std_probe and build_user have just generated these inputs.
    // Pass them explicitly; a standalone invocation must not guess at a
    // previous checkout's build cache.
    let mut cmd = Command::new("python3");
    cmd.arg(workspace().join("tools/ladybird/ak-rust/build-http.py"))
        .arg("--mixed-archive")
        .arg(std_probe.with_file_name("libr9_ak_textcodec.a"))
        .arg("--mixed-generated")
        .arg(std_probe.with_file_name("mixed-generated"))
        .arg("--native-build-json")
        .arg(std_probe.with_file_name("native-rust-build.json"))
        .arg("--cxx-cache")
        .arg(cxx_build.join("CMakeCache.txt"))
        .arg("--ak-headers")
        .arg(cxx_build.join("generated"))
        .arg("--output")
        .arg(&output);
    if verbose {
        println!("Executing {cmd:?}");
    }
    if !annotated_status(&mut cmd)?.success() {
        return Err("build actual LibHTTP C++ core guest failed".into());
    }
    Ok(output)
}

fn build_textcodec_probe(std_probe: &Path, verbose: bool) -> Result<PathBuf> {
    let output = std_probe.with_file_name("stdtextcodec");
    let cxx_build = workspace().join("target/cxxhello");
    // build_std_probe and build_user have just generated these inputs.
    // Pass them explicitly; a standalone invocation must not guess at a
    // previous checkout's build cache.
    let mut cmd = Command::new("python3");
    cmd.arg(workspace().join("tools/ladybird/ak-rust/build-textcodec.py"))
        .arg("--mixed-archive")
        .arg(std_probe.with_file_name("libr9_ak_textcodec.a"))
        .arg("--mixed-generated")
        .arg(std_probe.with_file_name("mixed-generated"))
        .arg("--cxx-cache")
        .arg(cxx_build.join("CMakeCache.txt"))
        .arg("--ak-headers")
        .arg(cxx_build.join("generated"))
        .arg("--output")
        .arg(&output);
    if verbose {
        println!("Executing {cmd:?}");
    }
    if !annotated_status(&mut cmd)?.success() {
        return Err("build actual LibTextCodec C++ wrapper guest failed".into());
    }
    Ok(output)
}

struct BuildStep {
    arch: Arch,
    config: Configuration,
    profile: Profile,
    semihosting: bool,
    network_smoke: bool,
    std_smoke: bool,
    input_smoke: bool,
    verbose: bool,
}

impl BuildStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let arch = Arch::from(matches);
        let config = load_config(arch, matches);
        let profile = Profile::from(matches);
        let semihosting = semihosting(matches);
        let network_smoke = network_smoke(matches);
        let std_smoke = std_smoke(matches);
        let input_smoke = input_smoke(matches);
        let verbose = verbose(matches);

        Self { arch, config, profile, semihosting, network_smoke, std_smoke, input_smoke, verbose }
    }

    fn run(self) -> Result<()> {
        if self.input_smoke && self.arch != Arch::X86_64 {
            return Err("input-smoke requires x86-64".into());
        }
        let user_bin = build_user(self.arch, self.profile, self.verbose)?;

        let mut cmd = Command::new(cargo());
        cmd.arg("build");
        set_user_bin(&mut cmd, &user_bin);
        if self.std_smoke {
            let probe = build_std_probe(false, self.verbose)?;
            cmd.env("R9_MIXED_PROBE", probe.with_file_name("stdmixed"));
            cmd.env("R9_AK_PROBE", probe.with_file_name("stdak"));
            cmd.env("R9_TEXTCODEC_PROBE", probe.with_file_name("stdcodec"));
            cmd.env("R9_IPC_PROBE", build_ipc_probe(&user_bin, &probe, self.verbose)?);
            cmd.env("R9_HTTP_PROBE", build_http_probe(&probe, self.verbose)?);
            cmd.env("R9_TEXTCODEC_CPP_PROBE", build_textcodec_probe(&probe, self.verbose)?);
            cmd.env("R9_GFX_PROBE", probe.with_file_name("stdgfx"));
            cmd.env("R9_FONTSRV_PROBE", probe.with_file_name("fontsrv"));
            cmd.env("R9_STD_PROBE", probe);
            cmd.arg("--features").arg("aarch64/std-smoke");
        }

        apply_to_build_step(
            &mut cmd,
            &self.config,
            &self.arch.target(),
            &self.profile,
            workspace().to_str().unwrap(),
        );

        cmd.current_dir(workspace());
        cmd.arg("--workspace");
        cmd.arg("--exclude").arg("xtask");
        // The user crates are built by build_user: the kernel's target spec
        // and linker script aren't for them.
        exclude_user(&mut cmd);
        exclude_other_arches(self.arch, &mut cmd);
        if self.semihosting {
            cmd.arg("--features").arg("aarch64/semihosting");
        }
        if self.network_smoke {
            cmd.arg("--features").arg("aarch64/network-smoke");
        }
        if self.input_smoke {
            cmd.arg("--features").arg("x86_64/input-smoke");
        }
        if self.profile == Profile::Release {
            cmd.arg("--release");
        }
        cmd.arg("-Z").arg("build-std=core,alloc");
        cmd.arg("-Z").arg("json-target-spec");
        if self.verbose {
            println!("Executing {cmd:?}");
        }
        let status = annotated_status(&mut cmd)?;
        if !status.success() {
            return Err("build kernel failed".into());
        }
        Ok(())
    }
}

struct DistStep {
    arch: Arch,
    profile: Profile,
    verbose: bool,
}

impl DistStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let arch = Arch::from(matches);
        let profile = Profile::from(matches);
        let verbose = verbose(matches);
        Self { arch, profile, verbose }
    }

    fn run(self) -> Result<()> {
        match self.arch {
            Arch::Aarch64 => {
                // Qemu needs a flat binary in order to handle device tree files correctly
                let mut cmd = Command::new(objcopy());
                cmd.arg("-O");
                cmd.arg("binary");
                cmd.arg(format!("target/{}/{}/aarch64", self.arch.target(), self.profile.dir()));
                cmd.arg(format!(
                    "target/{}/{}/aarch64-qemu",
                    self.arch.target(),
                    self.profile.dir()
                ));
                cmd.current_dir(workspace());
                if self.verbose {
                    println!("Executing {cmd:?}");
                }
                let status = annotated_status(&mut cmd)?;
                if !status.success() {
                    return Err("objcopy failed".into());
                }

                // Compress the binary.  We do this because they're much faster when used
                // for netbooting and qemu also accepts them.
                let mut cmd = Command::new("gzip");
                cmd.arg("-k");
                cmd.arg("-f");
                cmd.arg(format!(
                    "target/{}/{}/aarch64-qemu",
                    self.arch.target(),
                    self.profile.dir()
                ));
                cmd.current_dir(workspace());
                if self.verbose {
                    println!("Executing {cmd:?}");
                }
                let status = annotated_status(&mut cmd)?;
                if !status.success() {
                    return Err("gzip failed".into());
                }
            }
            Arch::X86_64 => {
                let mut cmd = Command::new(objcopy());
                cmd.arg("--input-target=elf64-x86-64");
                cmd.arg("--output-target=elf32-i386");
                cmd.arg(format!("target/{}/{}/x86_64", self.arch.target(), self.profile.dir()));
                cmd.arg(format!("target/{}/{}/r9.elf32", self.arch.target(), self.profile.dir()));
                cmd.current_dir(workspace());
                if self.verbose {
                    println!("Executing {cmd:?}");
                }
                let status = annotated_status(&mut cmd)?;
                if !status.success() {
                    return Err("objcopy failed".into());
                }
            }
            Arch::Riscv64 => {
                // Qemu needs a flat binary in order to handle device tree files correctly
                let mut cmd = Command::new(objcopy());
                cmd.arg("-O");
                cmd.arg("binary");
                cmd.arg(format!("target/{}/{}/riscv64", self.arch.target(), self.profile.dir()));
                cmd.arg(format!(
                    "target/{}/{}/riscv64-qemu",
                    self.arch.target(),
                    self.profile.dir()
                ));
                cmd.current_dir(workspace());
                if self.verbose {
                    println!("Executing {cmd:?}");
                }
                let status = annotated_status(&mut cmd)?;
                if !status.success() {
                    return Err("objcopy failed".into());
                }
            }
        };

        Ok(())
    }
}

struct QemuStep {
    arch: Arch,
    config: Configuration,
    profile: Profile,
    wait_for_gdb: bool,
    kvm: bool,
    dump_dtb: String,
    semihosting: bool,
    verbose: bool,
    trace_interrupts: bool,
}

impl QemuStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let arch = Arch::from(matches);
        let config = load_config(arch, matches);
        let profile = Profile::from(matches);
        let wait_for_gdb = matches.get_flag("gdb");
        let kvm = matches.get_flag("kvm");
        let dump_dtb: String = matches
            .try_get_one::<String>("dump_dtb")
            .ok()
            .flatten()
            .unwrap_or(&"".to_string())
            .clone();
        let verbose = verbose(matches);

        let trace_interrupts = matches.get_flag("trace-interrupts");
        Self {
            arch,
            config,
            profile,
            wait_for_gdb,
            kvm,
            dump_dtb,
            semihosting: false,
            verbose,
            trace_interrupts,
        }
    }

    fn run(self) -> Result<()> {
        let mut cmd = self.command(false)?;
        let status = annotated_status(&mut cmd)?;
        if !status.success() {
            return Err("qemu failed".into());
        }
        Ok(())
    }

    /// The QEMU command to run r9 with, with its serial console on stdio.
    fn command(&self, boot_smoke: bool) -> Result<Command> {
        let target = self.arch.target();
        let dir = self.profile.dir();
        let qemu_system = self.arch.qemu_system();

        if self.kvm && self.arch != Arch::X86_64 {
            return Err("KVM only supported under x86-64".into());
        }
        if self.trace_interrupts && self.arch != Arch::Aarch64 {
            return Err("trace-interrupts requires aarch64".into());
        }

        let cmd = match self.arch {
            Arch::Aarch64 => {
                let mut cmd = Command::new(qemu_system);

                apply_to_qemu_step(&mut cmd, &self.config);

                // TODO Choose UART at cmdline
                // If using UART0 (PL011), this enables serial
                cmd.arg("-nographic");

                // If using UART1 (MiniUART), this enables serial
                cmd.arg("-serial");
                cmd.arg("null");
                cmd.arg("-serial");
                cmd.arg("mon:stdio");

                if self.wait_for_gdb {
                    cmd.arg("-s").arg("-S");
                }
                cmd.arg("-kernel");
                cmd.arg(format!("target/{target}/{dir}/aarch64-qemu.gz"));
                if self.semihosting {
                    cmd.arg("-semihosting-config").arg("enable=on,target=native");
                }
                cmd.current_dir(workspace());
                // Exception tracing is intentionally explicit: native std
                // smoke emits millions of interrupt records, which can
                // overwhelm CI logging while the guest deadline is running.
                // Verbosity still reports commands and serial progress.
                if self.trace_interrupts {
                    cmd.args(["-d", "int"]);
                }
                if self.verbose {
                    println!("Executing {cmd:?}");
                }
                cmd
            }
            Arch::Riscv64 => {
                let mut cmd = Command::new(qemu_system);
                cmd.arg("-nographic");
                if boot_smoke {
                    // r9 parks nonzero harts at entry; only hart 0 may boot.
                    cmd.args([
                        "-machine", "virt", "-cpu", "rv64", "-smp", "1", "-m", "256", "-nic",
                        "none", "-monitor", "none",
                    ]);
                    cmd.arg("-kernel").arg(format!("target/{target}/{dir}/riscv64"));
                    cmd.current_dir(workspace());
                    if self.verbose {
                        println!("Executing {cmd:?}");
                    }
                    return Ok(cmd);
                }
                //cmd.arg("-curses");
                // cmd.arg("-bios").arg("none");
                let dump_dtb = &self.dump_dtb;
                if !dump_dtb.is_empty() {
                    cmd.arg("-machine").arg(format!("virt,dumpdtb={dump_dtb}"));
                } else {
                    cmd.arg("-machine").arg("virt");
                }
                cmd.arg("-cpu").arg("rv64");
                // FIXME: This is not needed as of now, and will only work once the
                // FIXME: disk.bin is also taken care of. Doesn't exist by default.
                if false {
                    cmd.arg("-drive").arg("file=disk.bin,format=raw,id=hd0");
                    cmd.arg("-device").arg("virtio-blk-device,drive=hd0");
                }
                cmd.arg("-netdev").arg("type=user,id=net0");
                cmd.arg("-device").arg("virtio-net-device,netdev=net0");
                cmd.arg("-smp").arg("4");
                cmd.arg("-m").arg("1024M");
                cmd.arg("-serial").arg("mon:stdio");
                if self.wait_for_gdb {
                    cmd.arg("-s").arg("-S");
                }
                cmd.arg("-d").arg("guest_errors,unimp");
                cmd.arg("-kernel");
                cmd.arg(format!("target/{target}/{dir}/riscv64"));
                cmd.current_dir(workspace());
                if self.verbose {
                    println!("Executing {cmd:?}");
                }
                cmd
            }
            Arch::X86_64 => {
                let mut cmd = Command::new(qemu_system);
                cmd.arg("-nographic");
                // cmd.arg("-display");
                // cmd.arg("curses");
                if self.kvm {
                    cmd.arg("-accel").arg("kvm");
                    cmd.arg("-cpu").arg("host,pdpe1gb,xsaveopt,fsgsbase,apic,msr");
                } else {
                    cmd.arg("-M").arg("q35");
                    cmd.arg("-cpu").arg("qemu64,pdpe1gb,xsaveopt,fsgsbase,apic,msr");
                }
                if boot_smoke {
                    cmd.args([
                        "-smp",
                        "2",
                        "-m",
                        "1024",
                        "-nic",
                        "none",
                        "-monitor",
                        "none",
                        "-no-reboot",
                    ]);
                } else {
                    cmd.args(["-smp", "8", "-s", "-m", "8192"]);
                }
                if self.wait_for_gdb {
                    cmd.arg("-s").arg("-S");
                }
                //cmd.arg("-device");
                //cmd.arg("ahci,id=ahci0");
                //cmd.arg("-drive");
                //cmd.arg("id=sdahci0,file=sdahci0.img,if=none");
                //cmd.arg("-device");
                //cmd.arg("ide-hd,drive=sdahci0,bus=ahci0.0");
                cmd.arg("-kernel");
                cmd.arg(format!("target/{target}/{dir}/r9.elf32"));
                cmd.current_dir(workspace());
                if self.verbose {
                    println!("Executing {cmd:?}");
                }
                cmd
            }
        };

        Ok(cmd)
    }
}

/// Keep the ordinary boot/shell deadline. The native std suite runs
/// multiple full upstream Rust and C++ guests; CI has intermittently
/// exhausted 60s in previously passing stdak stages, even before stdipc.
const SMOKE_TIMEOUT: Duration = Duration::from_secs(60);
const STD_SMOKE_TIMEOUT: Duration = Duration::from_secs(120);

fn smoke_timeout(std_smoke: bool) -> Duration {
    if std_smoke { STD_SMOKE_TIMEOUT } else { SMOKE_TIMEOUT }
}

/// What the smoke test types at the shell, each at its next prompt, with a
/// return ending a line, as a terminal sends it: factor 21; cat, a line for
/// it, and ^D, cat's end of file; a missing command; two- and three-stage
/// pipelines, including a literal pipe inside quotes; then a pipeline whose
/// first command fails; echo, so the last command succeeds; then the bind
/// round-trip: cat a file that isn't there, bind /dev over /bin, cat the
/// time through the mount, unmount /bin, and cat the time again, which must
/// fail now; and echo, so the last command succeeds and so does the shell,
/// which exits with its status; then rc's sequence, variables and redirect:
/// an assignment and an expansion on one line, two commands on one line,
/// and a redirect to the console; then a redirect that would create a
/// file where nothing creates one, and rm of a file no device removes,
/// both refused; then the current directory: cd /bin, ls . and a
/// relative exec there, cd .. and ls . at the root, cd dev by its
/// relative name, cd to a file there, which is refused, and a bare
/// cd back to the root, ls . again; then the process filesystem: ls /proc and ps, which
/// must list the shell and themselves; then the environment in /env,
/// and cd into it to read a variable by its relative name, and cd /
/// back; then the dup device: ls /fd and a redirect through /fd/1;
/// then serving and mounting /bin, exec'ing echo through the
/// mount (#114: a mounted executable's segment reads are 9P RPCs),
/// the mounted-exec failure cleanup regression, and chmod
/// through it; and
/// ^D, the shell's end of file.
const SHELL_INPUT: [&[u8]; 93] = [
    b"factor 21\r",
    // At once, as the console's read returns at most a line: the shell reads
    // "cat", and cat the rest, each line echoed as it arrives, before cat
    // prints it.
    b"cat\rtyped at the console\r\x04",
    b"nosuch\r",
    b"echo through two|cat\r",
    b"echo 'through three | literally' | cat | cat\r",
    b"nosuch | cat\r",
    b"echo typed at the shell\r",
    b"cat /bin/time\r",
    b"bind /dev /bin\r",
    b"cat /bin/time\r",
    b"unmount /bin\r",
    b"cat /bin/time\r",
    b"echo bind ok\r",
    b"x=hello; echo $x\r",
    b"echo hi; echo bye\r",
    b"echo to cons > /dev/cons\r",
    b"echo x > /bin/new\r",
    b"rm /bin/echo\r",
    b"cd /bin\r",
    b"ls .\r",
    b"./echo relative exec\r",
    b"cd ..\r",
    b"ls .\r",
    b"cd dev\r",
    b"cd time\r",
    b"cd\r",
    b"ls .\r",
    b"ls /proc\r",
    b"ps\r",
    // The environment: x, set by assignment earlier, before the cd
    // round trip, is in /env; a redirect creates y there from it; a
    // command writing /env itself sets z, which the next job on the
    // line expands; ls lists the group, status first, as it was
    // created first; and cd into /env reads y by its relative name,
    // before cd / takes the shell back to the root.
    b"echo $x > /env/y\r",
    b"cat /env/y\r",
    b"echo -n fromenv > /env/z; echo $z\r",
    b"ls /env\r",
    b"cd /env\r",
    b"cat y\r",
    b"cd /\r",
    // The dup device in /fd: ls lists the shell's descriptors
    // and their ctls (its own open of /fd is fd 3 while it
    // lists), and a redirect to /fd/1 writes through fd 1.
    b"ls /fd\r",
    b"echo through fd > /fd/1\r",
    // The network device and Ladybird's tab file system, the MVP
    // acceptance on #88: ls /net and the loopback interface, the
    // in-guest fixture DNS and HTTP servers announcing through
    // /net, ndbdns publishing #s/dns with the fixture as its
    // resolver, mounted after /net so /net/dns sits beside tcp
    // and udp, then ladybird served on #s/ladybird and mounted
    // over /proc.  A tab created by reading new navigates to
    // about:tabs, then to http://fixture.r9.test/ — the name
    // resolved by /net/dns over /net/udp, the page fetched over
    // /net/tcp, both loopback — and body, title, event and
    // history are read back, then unmount.  This runs before /bin
    // is mounted over, so the servers exec from the boot tree
    // directly.  The dns mount precedes ladybird's start so its
    // name space holds /net/dns.
    b"ls /net\r",
    b"cat /net/ipifc/0/local\r",
    // The /net lifecycle regression (#133): alias round trip,
    // >256-byte UDP datagrams connected and in headers mode,
    // conversation directory open/close, listener hangup freeing
    // its port, and reset-after-partial-data as an error.
    b"fixture net-regression\r",
    b"fixture vm-regression\r",
    b"fixture dns &\r",
    b"fixture http &\r",
    b"ndbdns 127.0.0.1 &\r",
    b"sleep 1\r",
    b"mount -a '#s/dns' /net\r",
    b"ladybird &\r",
    b"sleep 1\r",
    b"mount '#s/ladybird' /proc\r",
    b"cat /proc/new\r",
    b"echo about:tabs > /proc/tabs/1/url\r",
    b"cat /proc/tabs/1/body\r",
    b"cat /proc/tabs/1/title\r",
    b"cat /proc/tabs/1/history\r",
    b"echo http://fixture.r9.test/ > /proc/tabs/1/url\r",
    b"cat /proc/tabs/1/body\r",
    b"cat /proc/tabs/1/title\r",
    b"cat /proc/tabs/1/event\r",
    b"cat /proc/tabs/1/history\r",
    b"echo 'about:tabs Open tabs' > /proc/bookmarks\r",
    b"cat /proc/bookmarks\r",
    b"echo 'example.test session=abc' > /proc/cookies\r",
    b"cat /proc/cookies\r",
    // The #130 guest regressions, still on the mounted tab and
    // the loopback fixture: a Set-Cookie stored in the jar and
    // read back from cookies, the stored cookie sent on the next
    // navigation and echoed by the fixture, a chunked body
    // decoded, a redirect followed to its landing page with the
    // hop's cookie stored and sent, a redirect whose Location
    // authority ends at the query, and fid access refused both
    // through the mount and as raw Tread/Twrite frames on
    // mismatched fids, after which the jar is read back whole.
    b"echo http://fixture.r9.test/set-cookie > /proc/tabs/1/url\r",
    b"cat /proc/tabs/1/body\r",
    b"cat /proc/cookies\r",
    b"echo http://fixture.r9.test/echo-cookie > /proc/tabs/1/url\r",
    b"cat /proc/tabs/1/body\r",
    b"echo http://fixture.r9.test/chunked > /proc/tabs/1/url\r",
    b"cat /proc/tabs/1/body\r",
    b"cat /proc/tabs/1/title\r",
    b"echo http://fixture.r9.test/redirect > /proc/tabs/1/url\r",
    b"cat /proc/tabs/1/body\r",
    b"cat /proc/tabs/1/url\r",
    b"echo http://fixture.r9.test/redirect-query > /proc/tabs/1/url\r",
    b"cat /proc/tabs/1/body\r",
    b"cat /proc/tabs/1/url\r",
    b"fixture fid-access\r",
    b"cat /proc/cookies\r",
    b"unmount /proc\r",
    // The C++23 runtime subset (#125, #146): global ctor allocating on
    // the shared heap, C/C++ cross-reuse, vector, string_view; exact
    // output asserted in SERVE_OUTPUT.
    b"cxxhello\r",
    b"akhello\r",
    b"exportfs boot /bin &\r",
    b"sleep 1\r",
    b"mount '#s/boot' /bin\r",
    // O_NONBLOCK through the mount: exportfs stat claims the
    // boot tree's '/', the kernel channel is a mount, so cabi
    // must refuse on the kernel device letter (#191).
    b"cabismoke nonblock-mount\r",
    b"ls /bin\r",
    b"/bin/echo mounted exec ok\r",
    // Mounted-exec failure cleanup (#114): fixture serves a 9P
    // tree whose executable's segment read fails past exec's
    // point of no return (twice), then with an invalid argv,
    // asserting each child exits and the opened fid is clunked.
    b"fixture exec-cleanup\r",
    b"chmod 600 /bin/echo\r",
    b"chmod 600 '#s/boot'\r",
    b"\x04",
];

/// Preserve the ordinary loopback smoke byte-for-byte. In the separate
/// real-network lane change only the DNS upstream, then add a second
/// navigation to a name served by the external TCP/HTTP fixture.
fn smoke_input(network: bool) -> Vec<&'static [u8]> {
    let mut input = SHELL_INPUT.to_vec();
    if network {
        let dns = input
            .iter()
            .position(|&line| line == b"ndbdns 127.0.0.1 &\r")
            .expect("DNS smoke command");
        input[dns] = b"ndbdns 10.0.2.2 15354 &\r";
        let before_bookmarks = input
            .iter()
            .position(|&line| line == b"echo 'about:tabs Open tabs' > /proc/bookmarks\r")
            .expect("bookmark smoke command");
        let add: [&[u8]; 5] = [
            b"echo http://external.r9.test:18081/ > /proc/tabs/1/url\r",
            b"cat /proc/tabs/1/body\r",
            b"cat /proc/tabs/1/title\r",
            b"cat /proc/tabs/1/event\r",
            b"cat /proc/tabs/1/history\r",
        ];
        input.splice(before_bookmarks..before_bookmarks, add);
    }
    input
}

/// What the shell's session prints up to the bind round-trip's time read,
/// prompts and the console's echo of what's typed included, ^D's echo
/// dropped: factor's number, its factors and a blank line; the line typed
/// for cat, echoed, then printed; rc's error for the missing command;
/// pipeline output on its own line (not command echo); a failed stage
/// followed by a new prompt; echo's words; cat failing on /bin/time, which
/// isn't there yet; and the bind and the second cat's echo.  The time the
/// second cat prints has no newline, so it shares its line with the
/// unmount's prompt and echo, and its numbers change, so that line is
/// checked by `bind_time_line`, not here; what follows it is BIND_OUTPUT.
const SHELL_OUTPUT: [&str; 22] = [
    "% factor 21",
    "21",
    "     3",
    "     7",
    "",
    "% cat",
    "typed at the console",
    "typed at the console",
    "% nosuch",
    "nosuch: '/bin/nosuch' file does not exist",
    "% echo through two|cat",
    "through two",
    "% echo 'through three | literally' | cat | cat",
    "through three | literally",
    "% nosuch | cat",
    "nosuch: '/bin/nosuch' file does not exist",
    "% echo typed at the shell",
    "typed at the shell",
    "% cat /bin/time",
    "cat: can't open /bin/time: '/bin/time' file does not exist",
    "% bind /dev /bin",
    "% cat /bin/time",
];

/// What the shell's session prints after the bind round-trip's time read,
/// the third cat failing on /bin/time, which the unmount took away, echo's
/// words, and the sequence, variable and redirect commands' output, and
/// the refused create and remove: the redirect's create fails on the
/// root device, which creates nothing, and rm of a boot file fails the
/// same way; then the current directory's round trip: /bin's listing
/// and a relative exec from there, the root's listing from .. and
/// again from a bare cd, and cd to a file in /dev refused.  The
/// process filesystem's listing follows it, checked by
/// `proc_output_ok`, not here, as the pids change, and then the kernel's
/// report of the shell's exit after its last prompt.
const BIND_OUTPUT: [&str; 59] = [
    "% cat /bin/time",
    "cat: can't open /bin/time: '/bin/time' file does not exist",
    "% echo bind ok",
    "bind ok",
    "% x=hello; echo $x",
    "hello",
    "% echo hi; echo bye",
    "hi",
    "bye",
    "% echo to cons > /dev/cons",
    "to cons",
    "% echo x > /bin/new",
    "sh: /bin/new: '/bin/new' not supported",
    "% rm /bin/echo",
    "rm: '/bin/echo' not supported",
    "% cd /bin",
    "% ls .",
    "akhello",
    "bind",
    "cabismoke",
    "cat",
    "chmod",
    "cxxhello",
    "echo",
    "exportfs",
    "factor",
    "fixture",
    "ladybird",
    "ls",
    "mount",
    "ndbdns",
    "ps",
    "rm",
    "sh",
    "sleep",
    "unmount",
    "% ./echo relative exec",
    "relative exec",
    "% cd ..",
    "% ls .",
    "boot/",
    "bin/",
    "dev/",
    "env/",
    "fd/",
    "net/",
    "proc/",
    "% cd dev",
    "% cd time",
    "cd: time: not a directory",
    "% cd",
    "% ls .",
    "boot/",
    "bin/",
    "dev/",
    "env/",
    "fd/",
    "net/",
    "proc/",
];

/// What the shell's session prints for the environment, after `ps`:
/// the redirect creating /env/y from $x, cat reading it back, a
/// command writing /env/z and the next job expanding $z, ls listing
/// the group in creation order, and cd into /env to cat y by its
/// relative name, and cd / back to the root; then the dup device:
/// ls /fd listing the descriptors and their ctls, ls's own open of
/// /fd among them as fd 3, and a redirect writing through /fd/1.
const ENV_OUTPUT: [&str; 25] = [
    "% echo $x > /env/y",
    "% cat /env/y",
    "hello",
    "% echo -n fromenv > /env/z; echo $z",
    "fromenv",
    "% ls /env",
    "status",
    "x",
    "y",
    "z",
    "% cd /env",
    "% cat y",
    "hello",
    "% cd /",
    "% ls /fd",
    "0",
    "0ctl",
    "1",
    "1ctl",
    "2",
    "2ctl",
    "3",
    "3ctl",
    "% echo through fd > /fd/1",
    "through fd",
];

/// What the shell's session prints after `ps`: /net's listing and
/// the loopback interface, the fixture and DNS servers starting
/// silently, ladybird's tab round trip including the fixture
/// fetch through /net/dns and /net/tcp and the cookie, chunked,
/// redirect and fid-access regressions on the same mount, then
/// exportfs serving /bin
/// on #s/boot in the background, a second's sleep, the mount of the
/// served tree over /bin, the listing through the mount, in the
/// boot order, chmod through the mount refused by the boot tree,
/// and chmod of the service, which prints nothing, and then the
/// kernel's report of the shell's exit after its last prompt.  The
/// server and the mount print nothing.
const SERVE_OUTPUT: [&str; 166] = [
    "% ls /net",
    "tcp/",
    "udp/",
    "ipifc/",
    "% cat /net/ipifc/0/local",
    "127.0.0.1 255.0.0.0",
    "% fixture net-regression",
    "native /net readiness: ok",
    "native /net regression: ok",
    "% fixture vm-regression",
    "native VM region regression: ok",
    "% fixture dns &",
    "% fixture http &",
    "% ndbdns 127.0.0.1 &",
    "% sleep 1",
    "% mount -a '#s/dns' /net",
    "% ladybird &",
    "% sleep 1",
    "% mount '#s/ladybird' /proc",
    "% cat /proc/new",
    "1",
    "% echo about:tabs > /proc/tabs/1/url",
    "% cat /proc/tabs/1/body",
    "tabs",
    "1 about:tabs",
    "% cat /proc/tabs/1/title",
    "about:tabs",
    "% cat /proc/tabs/1/history",
    "* about:tabs",
    "% echo http://fixture.r9.test/ > /proc/tabs/1/url",
    "% cat /proc/tabs/1/body",
    "r9 fixture",
    "Fetched through /net.",
    "% cat /proc/tabs/1/title",
    "Fixture",
    "% cat /proc/tabs/1/event",
    "1 new",
    "1 load about:tabs",
    "1 load http://fixture.r9.test/",
    "% cat /proc/tabs/1/history",
    "  about:tabs",
    "* http://fixture.r9.test/",
    "% echo 'about:tabs Open tabs' > /proc/bookmarks",
    "% cat /proc/bookmarks",
    "about:tabs Open tabs",
    "% echo 'example.test session=abc' > /proc/cookies",
    "% cat /proc/cookies",
    "example.test session=abc",
    "% echo http://fixture.r9.test/set-cookie > /proc/tabs/1/url",
    "% cat /proc/tabs/1/body",
    "cookie set",
    "Stored from Set-Cookie.",
    "% cat /proc/cookies",
    "example.test session=abc",
    "fixture.r9.test session=guest42",
    "% echo http://fixture.r9.test/echo-cookie > /proc/tabs/1/url",
    "% cat /proc/tabs/1/body",
    "cookie echo",
    "Cookie: session=guest42",
    "% echo http://fixture.r9.test/chunked > /proc/tabs/1/url",
    "% cat /proc/tabs/1/body",
    "chunked body",
    "Decoded from chunks.",
    "% cat /proc/tabs/1/title",
    "Chunked",
    "% echo http://fixture.r9.test/redirect > /proc/tabs/1/url",
    "% cat /proc/tabs/1/body",
    "redirect landed",
    "Cookie: session=guest42; hop=landed",
    "% cat /proc/tabs/1/url",
    "http://fixture.r9.test/landed",
    "% echo http://fixture.r9.test/redirect-query > /proc/tabs/1/url",
    "% cat /proc/tabs/1/body",
    "r9 fixture",
    "Fetched through /net.",
    "% cat /proc/tabs/1/url",
    "http://fixture.r9.test?from=redirect",
    "% fixture fid-access",
    "mounted OWRITE read: inappropriate use of fd",
    "mounted OREAD write: inappropriate use of fd",
    "9P Tread on OWRITE fid: fid not readable",
    "9P Twrite on OREAD fid: fid not writable",
    "fid access smoke: ok",
    "% cat /proc/cookies",
    "example.test session=abc",
    "fixture.r9.test session=guest42",
    "fixture.r9.test hop=landed",
    "% unmount /proc",
    "% cxxhello",
    "cxxhello: shared heap cross-reuse ok",
    "cxxhello: ak probe ok (String+Vector+ErrorOr+RefPtr)",
    "hello from C++23 on r9: vector+string+optional+ctor+rtti ok",
    "cxxhello: atexit destructors ok",
    "cxxhello: shared C/C++ atexit order ok",
    "% akhello",
    "akhello: AK::Vector heap growth + ErrorOr/TRY ok",
    "akhello: AK::Error errno ok",
    "akhello: AK::Optional ok",
    "akhello: AK::StringView ok",
    "akhello: AK::Checked ok",
    "akhello: AK::Variant ok",
    "akhello: AK::Vector inline capacity ok",
    "akhello: AK::String + StringBuilder + Utf8View ok",
    "akhello: AK::Format ok",
    "akhello: posix_memalign + partial_ordering regressions ok",
    "akhello: fly-string + getpid + limits + mktime + printf regressions ok",
    "akhello: AK::fill_with_random unavailable unseeded (fail closed) ok",
    "akhello: LibCore ElapsedTimer + sleep_ms ok",
    "akhello: LibCore File write/read/seek/stat ok",
    "akhello: LibCore File append/buffered ok",
    "akhello: LibCore MustBeNew + truncate honestly unsupported ok",
    "akhello: LibCore open_regular_file_or_directory ok",
    "akhello: LibGC Cell/Ptr/Member/NanBoxedValue ok (pre-region, no heap/collector yet)",
    "akhello: LibWeb DOM MutationType fly strings ok (generated Export.h, no DOM)",
    "akhello: LibWebCommon PreferredColorScheme ok (generated Export.h, no CSSOM)",
    // LibWebCommon PixelUnits + SystemColor (#266): CSSPixels/
    // DevicePixels arithmetic + SystemColor TU in the guest; no
    // layout, style computation, painting or rendering yet.
    "akhello: LibWebCommon PixelUnits + SystemColor ok (no layout/painting yet)",
    // LibWeb CSS Units (#270): generated Units.h/cpp from the pinned
    // generator + Units.json; LengthUnit ratios/classification only,
    // no Length/CSSOM/layout.
    "akhello: LibWeb CSS Units ok (generated Units.h/cpp, no Length/CSSOM/layout)",
    // LibWeb CSS Keyword (#276): generated Keyword.h/cpp from the
    // pinned generator + Keywords.json; keyword table/name mapping
    // only, no CSS parser/CSSOM/layout.
    "akhello: LibWeb CSS Keyword ok (generated Keyword.h/cpp, no parser/CSSOM/layout)",
    // LibWeb CSS PseudoElement (#281): generated PseudoElement.h/cpp
    // + LibWebCommon enum header from the pinned generator +
    // PseudoElements.json; name/category table only, no CSS
    // parser/CSSOM/layout.
    "akhello: LibWeb CSS PseudoElement ok (generated PseudoElement.h/cpp, no parser/CSSOM/layout)",
    // LibWeb CSS TransformFunctions (#288): generated header-only
    // TransformFunction.h enum from the pinned generator +
    // TransformFunctions.json; enum table only, no CSS
    // parser/CSSOM/layout/transform application.
    "akhello: LibWeb CSS TransformFunctions ok (generated TransformFunctions.h, no parser/CSSOM/layout)",
    // LibWeb CSS PseudoClass (#290): generated header-only
    // PseudoClass.h enum from the pinned generator +
    // PseudoClasses.json; enum table only, no CSS
    // parser/CSSOM/selector matching/layout.
    "akhello: LibWeb CSS PseudoClass ok (generated PseudoClass.h, no parser/CSSOM/layout)",
    // LibWeb Forward-closure subset (#293): submodule
    // LibWebCommon/LibCompositing Forward.h + StyleEngineIdentifiers/
    // StyleRecordID distinct-numeric IDs; DescriptorID still blocked
    // on generated LibWeb/Bindings/Forward.h, no parser/CSSOM/layout.
    "akhello: LibWeb Forward-closure subset ok (StyleEngineIdentifiers/StyleRecordID, no DescriptorID/parser/CSSOM/layout)",
    // LibWebCommon HTML AutoplayPolicy (#296): real submodule TU,
    // name mapping only; no media element/autoplay decision yet.
    "akhello: LibWebCommon HTML AutoplayPolicy ok (real TU, no media/autoplay decision yet)",
    // LibThreading closure (#214): upstream Mutex/ConditionVariable/
    // Queue run; Thread::try_start fails closed ENOSYS (no thread
    // started) until kernel threads land (#143).
    "akhello: LibThreading Mutex/ConditionVariable/Queue ok, default cond timedwait ENOSYS (mutex reacquired), Thread started+joined, two pthreads mutex counter + cond ping-pong + distinct TLS/errno + guard once + detached + slot-reuse errno/key reset + key delete/recreate + signalled monotonic timedwait ok",
    // LibGfx groundwork (#233): Color header closure + first LibGfx
    // TU (RasterizerData.cpp) in the guest; no Bitmap/Font/rendering.
    "akhello: LibGfx Color/AffineTransform/Matrix4x4/FourCC + RasterizerData TU ok (no Bitmap/Font/rendering yet)",
    // LibGfx Bitmap closure (#239): create/fill/clone/crop/readback
    // in the guest; shareable ENOSYS, no Painter/codecs yet.
    "akhello: LibGfx Bitmap create/fill/clone/crop/readback ok (shareable ENOSYS, no Painter/codecs yet)",
    "akhello: ladybird_math transcendentals + libm surface ok (pinned libm provider, float variants)",
    // LibCore EventLoop closure (#184): pinned upstream EventLoop
    // over System::poll on waitread; timers/deferred/notifier
    // data+EOF/cross-thread wake/huge timer/churn, POLLOUT and
    // signals unsupported. Runs in both seeded and unseeded
    // lanes (no entropy dependence).
    "akhello: LibCore EventLoop wake saturation/teardown + poll duplicate/invalid snapshot ok (nonblocking wake pipe, EAGAIN coalescing)",
    "akhello: LibCore EventLoop timers/deferred/notifier data+EOF/cross-thread wake/huge timer/churn ok (poll over waitread, POLLOUT+signals unsupported)",
    "hello from real upstream AK on r9: vector+erroror+optional+stringview+checked+variant+string ok",
    "% exportfs boot /bin &",
    "% sleep 1",
    "% mount '#s/boot' /bin",
    "% cabismoke nonblock-mount",
    "cabi: nonblock mount refused ok",
    "% ls /bin",
    "akhello",
    "bind",
    "cabismoke",
    "cat",
    "chmod",
    "cxxhello",
    "echo",
    "exportfs",
    "factor",
    "fixture",
    "ladybird",
    "ls",
    "mount",
    "ndbdns",
    "ps",
    "rm",
    "sh",
    "sleep",
    "unmount",
    "% /bin/echo mounted exec ok",
    "mounted exec ok",
    "% fixture exec-cleanup",
    "exec cleanup segment failure 1: child exited, opened fid clunked",
    "exec cleanup segment failure 2: child exited, opened fid clunked",
    "exec cleanup invalid argv: child exited, opened fid clunked",
    "exec cleanup: ok (3 opens, 2 segment failures, 3 opened-fid clunks)",
    "% chmod 600 /bin/echo",
    "chmod: '/bin/echo' not supported",
    "% chmod 600 '#s/boot'",
    "% sh: exited",
];

fn smoke_serve_output(network: bool, entropy: bool) -> Vec<&'static str> {
    let mut output = SERVE_OUTPUT.to_vec();
    if entropy {
        // Seeded boot: akhello's fill_with_random regression
        // takes the seeded branch (see akhello.cpp).
        let at = output
            .iter()
            .position(|&line| {
                line == "akhello: AK::fill_with_random unavailable unseeded (fail closed) ok"
            })
            .expect("fill_with_random smoke output");
        output[at] = "akhello: AK::fill_with_random #c/random ok";
    }
    if network {
        let dns = output
            .iter()
            .position(|&line| line == "% ndbdns 127.0.0.1 &")
            .expect("DNS smoke output");
        output[dns] = "% ndbdns 10.0.2.2 15354 &";
        let before_bookmarks = output
            .iter()
            .position(|&line| line == "% echo 'about:tabs Open tabs' > /proc/bookmarks")
            .expect("bookmark smoke output");
        output.splice(
            before_bookmarks..before_bookmarks,
            [
                "% echo http://external.r9.test:18081/ > /proc/tabs/1/url",
                "% cat /proc/tabs/1/body",
                "external r9 fixture",
                "Fetched from QEMU peer.",
                "% cat /proc/tabs/1/title",
                "External fixture",
                "% cat /proc/tabs/1/event",
                "1 new",
                "1 load about:tabs",
                "1 load http://fixture.r9.test/",
                "1 load http://external.r9.test:18081/",
                "% cat /proc/tabs/1/history",
                "  about:tabs",
                "  http://fixture.r9.test/",
                "* http://external.r9.test:18081/",
            ],
        );
    }
    output
}

/// The shell's prompt, at the start of a line.
const PROMPT: &str = "% ";

/// A line of QEMU's output, as the smoke test checks it: lossily, so a byte
/// that isn't UTF-8 doesn't end the capture, without its return, and without
/// the ^Ds the console echoes as they're typed, which a terminal doesn't
/// show.
fn smoke_line(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim_end_matches('\r').replace('\x04', "")
}

/// The four numbers of `line`, if it's cat's output of /dev/time: Plan 9's
/// time text, each number right-aligned in its width and followed by a
/// space, and no newline, so the kernel's "cat: exited" follows it on its
/// line.
fn time_line(line: &str) -> Option<Vec<u64>> {
    let text = line.strip_suffix("cat: exited")?;
    let fields: Vec<u64> = text.split_whitespace().filter_map(|f| f.parse().ok()).collect();
    (text.len() == 78
        && [11, 33, 55, 77].iter().all(|&i| text.as_bytes()[i] == b' ')
        && fields.len() == 4)
        .then_some(fields)
}

/// How many prompts the shell has printed, in the complete `lines` and the
/// incomplete `partial`: a prompt wherever it appears, not only at the
/// start of a line.  The time file's text has no trailing newline, so the
/// prompt after `cat /bin/time` follows the time on its line, and a
/// start-of-line count never sees it — the shell then waits for input the
/// test never sends, and the test waits for a prompt that is already there,
/// until the timeout (CI run 47438885972).  No program output in this
/// session contains "% ", so every occurrence is a prompt the shell printed.
fn count_prompts(lines: &[String], partial: &[u8]) -> usize {
    lines.iter().map(|l| l.matches(PROMPT).count()).sum::<usize>()
        + smoke_line(partial).matches(PROMPT).count()
}

/// The four numbers of `line`, if it's the time read through the bind:
/// the same time text, but here the shell's next prompt and the unmount's
/// echo follow it on its line, since the time has no newline.
fn bind_time_line(line: &str) -> Option<Vec<u64>> {
    let text = line.strip_suffix("% unmount /bin")?;
    let fields: Vec<u64> = text.split_whitespace().filter_map(|f| f.parse().ok()).collect();
    (text.len() == 78
        && [11, 33, 55, 77].iter().all(|&i| text.as_bytes()[i] == b' ')
        && fields.len() == 4)
        .then_some(fields)
}

/// Whether the process filesystem's listing from `at` is right, and
/// where the shell's session continues after it: `ls /proc` lists the
/// trace file first and then at least two pid directories, as ls
/// marks one, and `ps` lists a Running process.  The pids change with
/// the boot, so they're checked by shape, not by number: a pid
/// directory is digits and a slash, and ps's lines hold a state.
/// The caller checks what follows, the serve round-trip and the
/// shell's exit.
fn proc_output_ok(lines: &[String], at: usize) -> Option<usize> {
    let mut i = at;
    if lines.get(i).is_none_or(|l| l != "% ls /proc") {
        return None;
    }
    i += 1;
    // The trace file first, then the pid directories, as procgen
    // lists them.
    if lines.get(i).is_some_and(|l| l == "trace") {
        i += 1;
    }
    let mut pids = 0;
    while let Some(l) = lines.get(i) {
        if l.starts_with(PROMPT) {
            break;
        }
        if l.len() < 2 || !l[..l.len() - 1].bytes().all(|b| b.is_ascii_digit()) || !l.ends_with('/')
        {
            return None;
        }
        pids += 1;
        i += 1;
    }
    if pids < 2 {
        return None;
    }
    if lines.get(i).is_none_or(|l| l != "% ps") {
        return None;
    }
    i += 1;
    let mut running = false;
    while let Some(l) = lines.get(i) {
        if l.starts_with(PROMPT) {
            break;
        }
        running |= l.contains("Running");
        i += 1;
    }
    (running && lines.get(i).is_some_and(|l| l.starts_with(PROMPT))).then_some(i)
}

/// Boot r9 under QEMU, and check that the user programs run: factor's output
/// must be exactly right, sleep and factor must both exit, cat must print the
/// time, echo must run after, and the shell last, printing exactly what
/// SHELL_OUTPUT says for what's typed at it, then the bind round-trip: cat
/// failing on /bin/time, bind putting /dev over /bin, cat reading the time
/// through the mount, unmount taking it away, and cat failing again, all
/// with no panic.  QEMU doesn't exit by itself, so it's killed once the
/// shell has exited, a program has failed, the kernel has panicked, or
/// SMOKE_TIMEOUT has passed.  With semihosting, the kernel makes QEMU exit,
/// with status 0 only if all succeeded, and that status must be 0 too.
const GUEST_PNG_NAMES: [&str; 55] = [
    "bitmap-rgba",
    "bitmap-bgra",
    "skia-raster",
    "skia-canvas",
    "skia-replay",
    "compositor-frame",
    "compositor-glyph-frame",
    "compositor-multi-font-frame",
    "font-glyph-raster",
    "fontsrv-client",
    "fontsrv-zero-advance",
    "css-cascade-paint",
    "css-box-model-paint",
    "css-retained-layout-cells",
    "css-sibling-block-flow",
    "css-dom-text-lines",
    "css-integrated-text-flow",
    "css-wrapped-text-flow",
    "css-document-tree",
    "css-document-wrapped-tree",
    "css-fetched-document",
    "css-fetched-compositor",
    "css-fetched-multi-document",
    "css-fetched-multi-compositor",
    "css-fetched-color-input-document",
    "css-fetched-color-input-compositor",
    "css-fetched-color-ref-document",
    "css-fetched-color-ref-compositor",
    "css-fetched-hwb-input-document",
    "css-fetched-hwb-input-compositor",
    "css-fetched-hwb-ref-document",
    "css-fetched-hwb-ref-compositor",
    "css-fetched-oklch-input-document",
    "css-fetched-oklch-input-compositor",
    "css-fetched-oklch-ref-document",
    "css-fetched-oklch-ref-compositor",
    "css-fetched-ua-document",
    "css-fetched-ua-compositor",
    "css-fetched-fixed-document",
    "css-fetched-fixed-compositor",
    "css-fetched-boxes-document",
    "css-fetched-boxes-compositor",
    "css-fetched-borders-document",
    "css-fetched-borders-compositor",
    "css-fetched-margins-document",
    "css-fetched-margins-compositor",
    "css-fetched-sizing-document",
    "css-fetched-sizing-compositor",
    "css-fetched-minmax-document",
    "css-fetched-minmax-compositor",
    "css-fetched-auto-margins-document",
    "css-fetched-auto-margins-compositor",
    "css-fetched-aligned-document",
    "css-fetched-aligned-compositor",
    "css-layout-primitives",
];

fn required_guest_png_names(seeded: bool) -> impl Iterator<Item = &'static str> {
    GUEST_PNG_NAMES.into_iter().filter(move |name| {
        seeded
            || (!name.starts_with("css-")
                && !matches!(*name, "compositor-glyph-frame" | "compositor-multi-font-frame"))
    })
}

fn fetched_capture_name(name: &str) -> bool {
    matches!(
        name,
        "css-fetched-document"
            | "css-fetched-compositor"
            | "css-fetched-multi-document"
            | "css-fetched-multi-compositor"
            | "css-fetched-color-input-document"
            | "css-fetched-color-input-compositor"
            | "css-fetched-color-ref-document"
            | "css-fetched-color-ref-compositor"
            | "css-fetched-hwb-input-document"
            | "css-fetched-hwb-input-compositor"
            | "css-fetched-hwb-ref-document"
            | "css-fetched-hwb-ref-compositor"
            | "css-fetched-oklch-input-document"
            | "css-fetched-oklch-input-compositor"
            | "css-fetched-oklch-ref-document"
            | "css-fetched-oklch-ref-compositor"
            | "css-fetched-ua-document"
            | "css-fetched-ua-compositor"
            | "css-fetched-fixed-document"
            | "css-fetched-fixed-compositor"
            | "css-fetched-boxes-document"
            | "css-fetched-boxes-compositor"
            | "css-fetched-borders-document"
            | "css-fetched-borders-compositor"
            | "css-fetched-margins-document"
            | "css-fetched-margins-compositor"
            | "css-fetched-sizing-document"
            | "css-fetched-sizing-compositor"
            | "css-fetched-minmax-document"
            | "css-fetched-minmax-compositor"
            | "css-fetched-auto-margins-document"
            | "css-fetched-auto-margins-compositor"
            | "css-fetched-aligned-document"
            | "css-fetched-aligned-compositor"
    )
}

fn verify_color_reftest_captures(lines: &[String], profile: &str) -> Result<()> {
    let names = ["input-document", "input-compositor", "ref-document", "ref-compositor"];
    let captures =
        names.map(|suffix| guest_png_capture(lines, &format!("css-fetched-{profile}-{suffix}")));
    let [input, detached_input, reference, detached_reference] = captures;
    let input = input?;
    if input != detached_input? || input != reference? || input != detached_reference? {
        return Err(format!("native upstream {profile} reftest images differ").into());
    }
    Ok(())
}

fn fetched_capture_record(line: &str) -> bool {
    line.strip_prefix("r9 guest-png ")
        .and_then(|record| record.split_once(' '))
        .is_some_and(|(name, _)| fetched_capture_name(name))
}

/// Read named captures from boot-time stdgfx or the bounded shell render.
/// These are actual PNG bytes from the previously decoded and asserted
/// native Bitmap and Skia raster fixtures, not host-created screenshots.
fn guest_png_capture(lines: &[String], name: &str) -> Result<Vec<u8>> {
    let (start, end) = if fetched_capture_name(name) {
        let (command, success) = if name.starts_with("css-fetched-color-input-") {
            (
                "% stdgfx color-input",
                "r9 upstream color input: original fetched HTML, native layout and replay ok",
            )
        } else if name.starts_with("css-fetched-color-ref-") {
            (
                "% stdgfx color-ref",
                "r9 upstream color reference: original fetched HTML, native layout and replay ok",
            )
        } else if name.starts_with("css-fetched-hwb-input-") {
            (
                "% stdgfx hwb-input",
                "r9 upstream hwb input: original fetched HTML, native layout and replay ok",
            )
        } else if name.starts_with("css-fetched-hwb-ref-") {
            (
                "% stdgfx hwb-ref",
                "r9 upstream hwb reference: original fetched HTML, native layout and replay ok",
            )
        } else if name.starts_with("css-fetched-oklch-input-") {
            (
                "% stdgfx oklch-input",
                "r9 upstream oklch input: original fetched HTML, native layout and replay ok",
            )
        } else if name.starts_with("css-fetched-oklch-ref-") {
            (
                "% stdgfx oklch-ref",
                "r9 upstream oklch reference: original fetched HTML, native layout and replay ok",
            )
        } else if name.starts_with("css-fetched-ua-") {
            (
                "% stdgfx fetched-ua",
                "r9 fetched UA document: pinned default CSS, author override and native layout ok",
            )
        } else if name.starts_with("css-fetched-fixed-") {
            (
                "% stdgfx fetched-fixed",
                "r9 fetched fixed document: mounted tab HTML, definite text height and replay ok",
            )
        } else if name.starts_with("css-fetched-aligned-") {
            (
                "% stdgfx fetched-aligned",
                "r9 fetched aligned document: mounted tab HTML, native wrapped line alignment and replay ok",
            )
        } else if name.starts_with("css-fetched-auto-margins-") {
            (
                "% stdgfx fetched-auto-margins",
                "r9 fetched auto margins document: mounted tab HTML, native horizontal auto margins and replay ok",
            )
        } else if name.starts_with("css-fetched-minmax-") {
            (
                "% stdgfx fetched-minmax",
                "r9 fetched minmax document: mounted tab HTML, native definite constraints and replay ok",
            )
        } else if name.starts_with("css-fetched-sizing-") {
            (
                "% stdgfx fetched-sizing",
                "r9 fetched sizing document: mounted tab HTML, native border box percentages and replay ok",
            )
        } else if name.starts_with("css-fetched-margins-") {
            (
                "% stdgfx fetched-margins",
                "r9 fetched margins document: mounted tab HTML, native signed sibling collapse and replay ok",
            )
        } else if name.starts_with("css-fetched-borders-") {
            (
                "% stdgfx fetched-borders",
                "r9 fetched borders document: mounted tab HTML, native solid border geometry and replay ok",
            )
        } else if name.starts_with("css-fetched-boxes-") {
            (
                "% stdgfx fetched-boxes",
                "r9 fetched boxes document: mounted tab HTML, native variable viewport and replay ok",
            )
        } else if name.starts_with("css-fetched-multi-") {
            (
                "% stdgfx fetched-multi",
                "r9 fetched multi-font document: mounted tab HTML, native layout and replay ok",
            )
        } else {
            (
                "% stdgfx fetched",
                "r9 fetched document: mounted tab HTML, native layout and replay ok",
            )
        };
        let start = lines
            .iter()
            .position(|line| line == command)
            .ok_or("missing fetched document command")?;
        let end = lines
            .iter()
            .position(|line| line == success)
            .ok_or("missing fetched document success")?;
        (start, end)
    } else {
        (0, lines.iter().position(|line| line == "stdgfx: exited").ok_or("missing stdgfx exit")?)
    };
    let prefix = format!("r9 guest-png {name} ");
    let mut records = lines
        .get(start..end)
        .ok_or("misordered guest capture")?
        .iter()
        .filter_map(|line| line.strip_prefix(&prefix));
    let encoded = records.next().ok_or("missing guest PNG capture")?;
    let max_hex = if name == "fontsrv-client" { 32768 } else { 8192 };
    if records.next().is_some()
        || encoded.len() > max_hex
        || encoded.len() % 2 != 0
        || (fetched_capture_name(name)
            && lines.iter().filter(|line| line.starts_with(&prefix)).count() != 1)
    {
        return Err("ambiguous or oversized guest PNG capture".into());
    }
    let bytes = encoded
        .as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let high = char::from(pair[0]).to_digit(16).ok_or("invalid guest PNG hex")?;
            let low = char::from(pair[1]).to_digit(16).ok_or("invalid guest PNG hex")?;
            Ok((high * 16 + low) as u8)
        })
        .collect::<std::result::Result<Vec<_>, &str>>()?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || !bytes.ends_with(b"\x00\x00\x00\x00IEND\xae\x42\x60\x82")
    {
        return Err("invalid or incomplete guest PNG capture".into());
    }
    Ok(bytes)
}

/// Every fetched case and its status check belongs to exactly one seeded
/// shard; the entire non-fetched boot, shell and native checks repeat.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum FetchedShard {
    Full,
    PagesAndColors,
    Layout,
}

impl FetchedShard {
    fn select<T: PartialEq>(self, all: &[T], first_layout_case: T, status: T) -> Result<&[T]> {
        if self == Self::Full {
            return Ok(all);
        }
        let mut starts = all.iter().enumerate().filter(|(_, x)| **x == first_layout_case);
        let (split, _) = starts.next().ok_or("missing first layout case")?;
        if starts.next().is_some() || split == 0 || all[split - 1] != status {
            return Err("invalid fetched smoke shard boundary".into());
        }
        Ok(match self {
            Self::Full => all,
            Self::PagesAndColors => &all[..split],
            Self::Layout => &all[split..],
        })
    }

    fn captures(self, seeded: bool) -> impl Iterator<Item = &'static str> {
        required_guest_png_names(seeded).filter(move |name| {
            if !fetched_capture_name(name) || self == Self::Full {
                return true;
            }
            let layout = [
                "css-fetched-boxes-",
                "css-fetched-borders-",
                "css-fetched-margins-",
                "css-fetched-sizing-",
                "css-fetched-minmax-",
                "css-fetched-auto-margins-",
                "css-fetched-aligned-",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix));
            match self {
                Self::Full => true,
                Self::PagesAndColors => !layout,
                Self::Layout => layout,
            }
        })
    }
}

fn fetched_commands() -> Vec<&'static [u8]> {
    vec![
        b"echo http://fixture.r9.test/render > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-multi > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-multi\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-fixed > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-fixed\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-ua > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-ua\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/ref/input/color-rgb.html > /proc/tabs/1/url\r".as_slice(),
        b"stdgfx color-input\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/ref/expected/color-rgb-ref.html > /proc/tabs/1/url\r"
            .as_slice(),
        b"stdgfx color-ref\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/ref/input/color-hwb.html > /proc/tabs/1/url\r".as_slice(),
        b"stdgfx hwb-input\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/ref/expected/color-hwb-ref.html > /proc/tabs/1/url\r"
            .as_slice(),
        b"stdgfx hwb-ref\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/ref/input/color-oklch.html > /proc/tabs/1/url\r".as_slice(),
        b"stdgfx oklch-input\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/ref/expected/color-oklch-ref.html > /proc/tabs/1/url\r"
            .as_slice(),
        b"stdgfx oklch-ref\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-boxes > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-boxes\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-borders > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-borders\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-margins > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-margins\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-sizing > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-sizing\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-minmax > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-minmax\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-auto-margins > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-auto-margins\r".as_slice(),
        b"cat /env/status\r".as_slice(),
        b"echo http://fixture.r9.test/render-aligned > /proc/tabs/1/url\r".as_slice(),
        b"cat /proc/tabs/1/title\r".as_slice(),
        b"stdgfx fetched-aligned\r".as_slice(),
        b"cat /env/status\r".as_slice(),
    ]
}

fn fetched_output(seeded: bool) -> Vec<&'static str> {
    let mut fetched = vec![
        "% echo http://fixture.r9.test/render > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native render fixture",
        "% stdgfx fetched",
    ];
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched compositor: mounted HTML tape, native font files and detached PNG pixels equal ok",
            "r9 actual document style tree: preorder, inherited winners, reset and retained font ok",
            "r9 fetched document: mounted tab HTML, native layout and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-multi > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native render fixture",
        "% stdgfx fetched-multi",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched multi-font compositor: inherited distinct sizes, native font files and detached PNG pixels equal ok",
            "r9 actual document style tree: preorder, inherited winners, reset and retained font ok",
            "r9 fetched multi-font document: mounted tab HTML, native layout and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched multi-font document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-fixed > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native render fixture",
        "% stdgfx fetched-fixed",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched fixed compositor: definite text height and detached PNG pixels equal ok",
            "r9 actual document style tree: preorder, inherited winners, reset and retained font ok",
            "r9 fetched fixed document: mounted tab HTML, definite text height and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched fixed document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-ua > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native UA fixture",
        "% stdgfx fetched-ua",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched UA compositor: default block display, margins and detached pixels equal ok",
            "r9 fetched UA document: pinned default CSS, author override and native layout ok",
        ]);
    } else {
        fetched.push("r9 fetched UA document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/ref/input/color-rgb.html > /proc/tabs/1/url",
        "% stdgfx color-input",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 upstream color reftest compositor: native font and detached PNG pixels equal ok",
            "r9 upstream color input: original fetched HTML, native layout and replay ok",
        ]);
    } else {
        fetched.push("r9 upstream color input: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/ref/expected/color-rgb-ref.html > /proc/tabs/1/url",
        "% stdgfx color-ref",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 upstream color reftest compositor: native font and detached PNG pixels equal ok",
            "r9 upstream color reference: original fetched HTML, native layout and replay ok",
        ]);
    } else {
        fetched.push("r9 upstream color reference: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/ref/input/color-hwb.html > /proc/tabs/1/url",
        "% stdgfx hwb-input",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 upstream color reftest compositor: native font and detached PNG pixels equal ok",
            "r9 upstream hwb input: original fetched HTML, native layout and replay ok",
        ]);
    } else {
        fetched.push("r9 upstream hwb input: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/ref/expected/color-hwb-ref.html > /proc/tabs/1/url",
        "% stdgfx hwb-ref",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 upstream color reftest compositor: native font and detached PNG pixels equal ok",
            "r9 upstream hwb reference: original fetched HTML, native layout and replay ok",
        ]);
    } else {
        fetched.push("r9 upstream hwb reference: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/ref/input/color-oklch.html > /proc/tabs/1/url",
        "% stdgfx oklch-input",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 upstream color reftest compositor: native font and detached PNG pixels equal ok",
            "r9 upstream oklch input: original fetched HTML, native layout and replay ok",
        ]);
    } else {
        fetched.push("r9 upstream oklch input: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/ref/expected/color-oklch-ref.html > /proc/tabs/1/url",
        "% stdgfx oklch-ref",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 upstream color reftest compositor: native font and detached PNG pixels equal ok",
            "r9 upstream oklch reference: original fetched HTML, native layout and replay ok",
        ]);
    } else {
        fetched.push("r9 upstream oklch reference: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-boxes > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native boxes fixture",
        "% stdgfx fetched-boxes",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched boxes compositor: no font resources, actual variable extent and detached pixels equal ok",
            "r9 fetched boxes document: mounted tab HTML, native variable viewport and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched boxes document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-borders > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native borders fixture",
        "% stdgfx fetched-borders",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched borders compositor: native solid borders, auto widths and detached pixels equal ok",
            "r9 fetched borders document: mounted tab HTML, native solid border geometry and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched borders document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-margins > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native margins fixture",
        "% stdgfx fetched-margins",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched margins compositor: collapsed signed margins and detached pixels equal ok",
            "r9 fetched margins document: mounted tab HTML, native signed sibling collapse and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched margins document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-sizing > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native sizing fixture",
        "% stdgfx fetched-sizing",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched sizing compositor: definite percentage bases and detached pixels equal ok",
            "r9 fetched sizing document: mounted tab HTML, native border box percentages and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched sizing document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-minmax > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native minmax fixture",
        "% stdgfx fetched-minmax",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched minmax compositor: native definite constraints and detached pixels equal ok",
            "r9 fetched minmax document: mounted tab HTML, native definite constraints and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched minmax document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-auto-margins > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native auto margins fixture",
        "% stdgfx fetched-auto-margins",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched auto margins compositor: normal-flow horizontal margins and detached pixels equal ok",
            "r9 fetched auto margins document: mounted tab HTML, native horizontal auto margins and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched auto margins document: unseeded rejected before open");
    }
    fetched.extend([
        "% cat /env/status",
        "% echo http://fixture.r9.test/render-aligned > /proc/tabs/1/url",
        "% cat /proc/tabs/1/title",
        "Native render fixture",
        "% stdgfx fetched-aligned",
    ]);
    if seeded {
        fetched.extend([
            "compositor fixture: peer closed",
            "r9 fetched aligned compositor: native line alignment and detached PNG pixels equal ok",
            "r9 actual document style tree: preorder, inherited winners, reset and retained font ok",
            "r9 fetched aligned document: mounted tab HTML, native wrapped line alignment and replay ok",
        ]);
    } else {
        fetched.push("r9 fetched aligned document: unseeded rejected before open");
    }
    fetched.push("% cat /env/status");
    fetched
}

/// Build once; each independent guest retains its DTB, 120s deadline,
/// full common smoke checks and assigned fetched fixtures.
fn run_smoke_lanes(
    both: bool,
    seeded: bool,
    mut smoke: impl FnMut(bool, FetchedShard) -> Result<()>,
) -> Result<()> {
    if both {
        if seeded {
            return Err("std-smoke-both conflicts with entropy-smoke".into());
        }
        smoke(false, FetchedShard::Full)?;
        smoke(true, FetchedShard::PagesAndColors)?;
        smoke(true, FetchedShard::Layout)
    } else {
        smoke(seeded, FetchedShard::Full)
    }
}

struct SmokeStep {
    qemu: QemuStep,
    network_smoke: bool,
    std_smoke: bool,
    entropy_smoke: bool,
    fetched_shard: FetchedShard,
}

impl SmokeStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let arch = Arch::from(matches);
        let qemu = QemuStep {
            arch,
            config: load_config(arch, matches),
            profile: Profile::from(matches),
            wait_for_gdb: false,
            kvm: false,
            dump_dtb: String::new(),
            semihosting: semihosting(matches),
            verbose: verbose(matches),
            trace_interrupts: matches.get_flag("trace-interrupts"),
        };
        Self {
            qemu,
            network_smoke: network_smoke(matches),
            std_smoke: std_smoke(matches),
            entropy_smoke: matches.get_flag("entropy-smoke"),
            fetched_shard: FetchedShard::Full,
        }
    }

    fn validate(&self) -> Result<()> {
        if self.qemu.trace_interrupts && self.qemu.arch != Arch::Aarch64 {
            return Err("trace-interrupts requires aarch64".into());
        }
        if self.std_smoke && (self.qemu.arch != Arch::Aarch64 || !self.qemu.semihosting) {
            return Err("std-smoke requires aarch64 and semihosting".into());
        }
        if self.network_smoke && (self.qemu.arch != Arch::Aarch64 || !self.qemu.semihosting) {
            return Err("network-smoke requires aarch64 and semihosting".into());
        }
        match self.qemu.arch {
            Arch::Aarch64 => Ok(()),
            Arch::X86_64 | Arch::Riscv64 if !self.qemu.semihosting => Ok(()),
            Arch::X86_64 => Err("smoke test: x86-64 does not use semihosting".into()),
            Arch::Riscv64 => Err("smoke test: RISC-V does not use semihosting".into()),
        }
    }

    fn run(mut self) -> Result<()> {
        let screenshot_dir = workspace().join("target/r9-screenshots").join(format!(
            "{}-{}",
            self.qemu.arch.to_string().to_lowercase(),
            if self.entropy_smoke { "seeded" } else { "unseeded" }
        ));
        // Never upload a stale screenshot from an earlier local/CI run.
        if self.std_smoke {
            for name in GUEST_PNG_NAMES {
                if self.fetched_shard == FetchedShard::Layout
                    && (!fetched_capture_name(name)
                        || !self.fetched_shard.captures(true).any(|n| n == name))
                {
                    continue;
                }
                match std::fs::remove_file(screenshot_dir.join(format!("{name}.png"))) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        if self.entropy_smoke {
            // QEMU's ARM loader randomizes existing rng-seed properties
            // from qemu_guest_getrandom_nofail on reset. This file contains
            // only a zero placeholder, not a seed. No host seed passed on
            // the command line, in logs or persisted in the guest image.
            let config = self.qemu.config.qemu.as_mut().ok_or("missing QEMU configuration")?;
            let base = config.dtb.as_ref().ok_or("entropy smoke requires a DTB")?;
            let template = workspace().join("target/entropy-smoke-template.dtb");
            std::fs::copy(workspace().join(base), &template)?;
            let status = Command::new("fdtput")
                .arg("-t")
                .arg("bx")
                .arg(&template)
                .args(["/chosen", "rng-seed"])
                .args(["00"; 32])
                .status()?;
            if !status.success() {
                return Err("couldn't add QEMU rng-seed placeholder to DTB".into());
            }
            config.dtb = Some(template.to_string_lossy().into_owned());
        }
        match self.qemu.arch {
            Arch::X86_64 => return x86_smoke::run(self.qemu.command(true)?),
            Arch::Riscv64 => return riscv_smoke::run(self.qemu.command(true)?),
            Arch::Aarch64 => {}
        }
        let mut cmd = self.qemu.command(false)?;
        let fixture = if self.network_smoke {
            // QEMU's on-board GENET; host loopback is the SLIRP
            // gateway at 10.0.2.2. The fixture is an external test
            // peer, not an implementation of guest networking.
            cmd.args(["-nic", "user,mac=52:54:00:12:34:56"]);
            Some(network_peer::Peer::start()?)
        } else {
            None
        };
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", cmd.get_program().display()))?;
        let stdout = child.stdout.take().ok_or("smoke test: no stdout from QEMU")?;
        let mut stdin = child.stdin.take().ok_or("smoke test: no stdin to QEMU")?;

        // Read QEMU's output on another thread, so the wait can time out.
        // It's sent as it comes, not a line at a time, as the shell's prompt
        // ends without a newline.
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut r = stdout;
            let mut buf = [0; 4096];
            while let Ok(n @ 1..) = r.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });

        let started = Instant::now();
        let timeout = smoke_timeout(self.std_smoke);
        let deadline = started + timeout;
        let mut last_serial = started;
        let mut lines: Vec<String> = Vec::new();
        // What's come since the last newline.
        let mut partial: Vec<u8> = Vec::new();
        let mut timed_out = false;
        let mut exited = false;
        let mut typed = 0;
        let mut shell_input = smoke_input(self.network_smoke);
        if self.std_smoke {
            let at = shell_input
                .iter()
                .position(|&line| line == b"mount -a '#s/dns' /net\r")
                .expect("DNS mount command");
            shell_input.splice(
                at + 1..at + 1,
                [b"stdhttp network\r".as_slice(), b"cat /env/status\r".as_slice()],
            );
        }
        if self.std_smoke {
            let at = shell_input
                .iter()
                .position(|&line| line == b"unmount /proc\r")
                .expect("tab mount command");
            let commands = fetched_commands();
            let selected = self.fetched_shard.select(
                &commands,
                b"echo http://fixture.r9.test/render-boxes > /proc/tabs/1/url\r".as_slice(),
                b"cat /env/status\r".as_slice(),
            )?;
            shell_input.splice(at..at, selected.iter().copied());
        }
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(bytes) => {
                    last_serial = Instant::now();
                    partial.extend_from_slice(&bytes);
                    let mut done = false;
                    while let Some(i) = partial.iter().position(|&b| b == b'\n') {
                        let line = smoke_line(&partial[..i]);
                        partial.drain(..=i);
                        // The shell has exited, successfully or not, a
                        // program has failed, which stops the rest running,
                        // or the kernel has panicked: there's nothing more to
                        // wait for, unless the kernel will make QEMU exit.
                        done |= !self.qemu.semihosting
                            && (line.contains("sh: exited")
                                || line.contains(": exited with status")
                                || line.contains("panicked"));
                        if self.std_smoke
                            && self.qemu.verbose
                            && (line.starts_with("r9 actual ") || line.starts_with("std"))
                        {
                            eprintln!(
                                "std smoke progress at {:.3}s: {line}",
                                started.elapsed().as_secs_f64()
                            );
                        }
                        lines.push(line);
                    }
                    // Type at each prompt the shell prints, once it's printed,
                    // so the console's echo follows it.  Errors are ignored:
                    // QEMU may have exited, which is reported below.
                    let prompts = count_prompts(&lines, &partial);
                    if typed < shell_input.len() && prompts > typed {
                        if self.std_smoke && self.qemu.verbose {
                            eprintln!(
                                "std smoke command at {:.3}s: {}",
                                started.elapsed().as_secs_f64(),
                                String::from_utf8_lossy(shell_input[typed]).trim_end()
                            );
                        }
                        let _ = stdin.write_all(shell_input[typed]).and_then(|_| stdin.flush());
                        typed += 1;
                    }
                    if done {
                        break;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    timed_out = true;
                    break;
                }
                // QEMU exited.
                Err(RecvTimeoutError::Disconnected) => {
                    exited = true;
                    break;
                }
            }
        }
        // Errors are ignored: QEMU may already have exited.
        let _ = child.kill();
        let status = child.wait();

        // Whether `want` is an exact line, and where, so the order of the
        // exit lines can be checked too.
        let has = |want: &str| lines.iter().any(|l| l == want);
        let at = |want: &str| lines.iter().position(|l| l == want);
        let before = |a: &str, b: &str| match (at(a), at(b)) {
            (Some(x), Some(y)) => x < y,
            _ => false,
        };
        // factor's whole output, in order: its argument, its factors, and the
        // blank line it prints after them.
        let factor_exact = has("9007195909437503")
            && has("     94906247")
            && has("     94906249")
            && at("     94906249").is_some_and(|i| lines.get(i + 1).is_some_and(|l| l.is_empty()));
        // cat /dev/time's output, whose last number is the counter's
        // frequency, which the kernel prints at boot.
        let hz = lines.iter().find_map(|l| {
            l.strip_prefix("Counter frequency: ")?.strip_suffix(" Hz")?.parse::<u64>().ok()
        });
        let time_at = lines.iter().position(|l| time_line(l).is_some_and(|f| Some(f[3]) == hz));
        // Then the shell's session, exactly, and the bind round-trip
        // after it: the time read through the mount is the line right
        // after SHELL_OUTPUT, its numbers checked against the counter's
        // frequency, and BIND_OUTPUT starts right after that line.
        let shell_at = lines.windows(SHELL_OUTPUT.len()).position(|w| w == SHELL_OUTPUT);
        let mut bind_output = BIND_OUTPUT.to_vec();
        if self.std_smoke {
            let at = bind_output
                .iter()
                .position(|&line| line == "unmount")
                .expect("boot directory listing");
            bind_output.splice(at..at, ["stdgfx", "stdhttp"]);
            let at = bind_output.iter().position(|&line| line == "fixture").expect("boot listing");
            bind_output.insert(at + 1, "fontsrv");
        }
        let bind_at = shell_at.and_then(|s| {
            let t = s + SHELL_OUTPUT.len();
            let time_ok =
                lines.get(t).is_some_and(|l| bind_time_line(l).is_some_and(|f| Some(f[3]) == hz));
            let b = t + 1;
            (time_ok
                && lines.len() >= b + bind_output.len()
                && lines[b..b + bind_output.len()] == bind_output)
                .then_some(b)
        });
        // Then the process filesystem's listing, right after
        // BIND_OUTPUT: ls /proc and ps, and after it the serve
        // round-trip and the shell's exit.
        let proc_at = bind_at.and_then(|b| proc_output_ok(&lines, b + bind_output.len()));
        // Then the environment, right after the /proc listing,
        // and the serve round-trip right after that.
        let env_at = proc_at.and_then(|p| {
            (lines.len() >= p + ENV_OUTPUT.len() && lines[p..p + ENV_OUTPUT.len()] == ENV_OUTPUT)
                .then_some(p + ENV_OUTPUT.len())
        });
        let mut serve_output = smoke_serve_output(self.network_smoke, self.entropy_smoke);
        if self.std_smoke {
            let at = serve_output
                .iter()
                .position(|&line| line == "unmount")
                .expect("mounted boot directory listing");
            serve_output.splice(at..at, ["stdgfx", "stdhttp"]);
            let at = serve_output
                .iter()
                .position(|&line| line == "fixture")
                .expect("mounted boot listing");
            serve_output.insert(at + 1, "fontsrv");
            let at = serve_output
                .iter()
                .position(|&line| line == "% mount -a '#s/dns' /net")
                .expect("DNS mount output");
            serve_output.splice(at + 1..at + 1, ["% stdhttp network", "r9 actual LibHTTP client: mounted DNS, native /net TCP, GET/HEAD/chunked/404 and malformed responses ok", "% cat /env/status"]);
        }
        if self.std_smoke {
            let at = serve_output
                .iter()
                .position(|&line| line == "% unmount /proc")
                .expect("tab unmount output");
            let fetched = fetched_output(self.entropy_smoke);
            let selected = self.fetched_shard.select(
                &fetched,
                "% echo http://fixture.r9.test/render-boxes > /proc/tabs/1/url",
                "% cat /env/status",
            )?;
            serve_output.splice(at..at, selected.iter().copied());
        }
        let serve_ok = env_at.is_some_and(|p| {
            lines[p..]
                .iter()
                .filter(|line| !self.std_smoke || !fetched_capture_record(line))
                .take(serve_output.len())
                .map(String::as_str)
                .eq(serve_output.iter().copied())
        });
        let qemu_exited = |status: &std::io::Result<process::ExitStatus>| match status {
            Ok(s) => format!("QEMU exited with {s}"),
            Err(e) => format!("QEMU exited: {e}"),
        };
        let failure = if exited && !self.qemu.semihosting {
            Some(qemu_exited(&status))
        } else if lines.iter().any(|l| l.contains("panicked")) {
            Some("the kernel panicked".to_string())
        } else if self.qemu.semihosting && timed_out {
            Some(format!(
                "timed out after {}s before QEMU exited (last serial input at {:.3}s)",
                timeout.as_secs(),
                last_serial.duration_since(started).as_secs_f64()
            ))
        } else if self.qemu.semihosting && !matches!(&status, Ok(s) if s.success()) {
            Some(qemu_exited(&status))
        } else if self.network_smoke
            && (!has("genet udp peer smoke: ok")
                || !has("native /net/udp peer smoke: ok")
                || !has("native /net/udp readiness delayed: ok")
                || !has("fixture external-udp: exited")
                || !has("native /net/tcp peer smoke: ok")
                || !has("native /net/tcp readiness delayed: ok")
                || !has("fixture external-tcp: exited")
                || fixture.as_ref().is_none_or(|p| !p.complete()))
        {
            Some(format!(
                "real GENET UDP/TCP/DNS/HTTP peer exchange did not pass ({})",
                fixture.as_ref().map_or_else(|| "no peer".to_string(), |p| p.status())
            ))
        } else if self.std_smoke
            && (!has("native framebuffer rejected malformed geometry and RAM overlap: ok")
                || !has("native framebuffer rejected stale and malformed completed frames: ok")
                || !has("native framebuffer scanout ready: 320x240 RGB565 pitch 640")
                || !has(
                    "native 9P surface private scanout: 320x240 RGB565 complete frame, invalid writes and teardown ok",
                )
                || !has("stdgfx scanout: exited"))
        {
            Some("the native framebuffer scanout fixture did not pass".to_string())
        } else if !has("quickfit misc unlink regression: ok") {
            Some("the guest QuickFit misc list regression did not pass".to_string())
        } else if !has("user thread pointer context: ok") {
            Some("the guest thread pointer fork/yield/exec regression did not pass".to_string())
        } else if !has("rfmem thread smoke: ok") {
            Some("the guest RFMEM shared-address-space thread regression did not pass".to_string())
        } else if !has("sleep deadline: ok") {
            Some("the guest sleep deadline regression did not pass".to_string())
        } else if !has("pipe readiness: ok") {
            Some("the guest nonconsuming pipe readiness smoke test did not pass".to_string())
        } else if !has("pipe smoke: ok") {
            Some("the guest pipe syscall smoke test did not pass".to_string())
        } else if self.qemu.arch == Arch::Aarch64 && !has("mouse smoke: ok") {
            Some("the guest mouse device smoke test did not pass".to_string())
        } else if !factor_exact {
            Some("factor's output isn't exactly right".to_string())
        } else if !has("factor: exited") {
            Some("factor didn't exit successfully".to_string())
        } else if !has("sleep: exited") {
            Some("sleep didn't exit successfully".to_string())
        } else if time_at.is_none() {
            Some("cat didn't print the time, or didn't exit successfully".to_string())
        } else if !has("hello world") {
            Some("echo didn't print \"hello world\"".to_string())
        } else if !has("echo: exited") {
            Some(if timed_out {
                "timed out before echo exited".to_string()
            } else {
                "echo didn't exit successfully".to_string()
            })
        } else if !before("factor: exited", "echo: exited") {
            Some("echo didn't run after factor".to_string())
        } else if shell_at.is_none() {
            Some(if timed_out {
                "timed out before the shell exited".to_string()
            } else {
                "the shell's session isn't exactly right".to_string()
            })
        } else if bind_at.is_none() {
            Some(if timed_out {
                "timed out before the bind round-trip finished".to_string()
            } else {
                "the bind round-trip isn't exactly right".to_string()
            })
        } else if proc_at.is_none() {
            Some(if timed_out {
                "timed out before the /proc listing finished".to_string()
            } else {
                "the /proc listing isn't right".to_string()
            })
        } else if env_at.is_none() {
            Some(if timed_out {
                "timed out before the environment round-trip finished".to_string()
            } else {
                "the environment round-trip isn't right".to_string()
            })
        } else if !serve_ok {
            Some(if timed_out {
                "timed out before the serve round-trip finished".to_string()
            } else {
                "the serve round-trip isn't right".to_string()
            })
        } else if self.std_smoke
            && (!before(
                "r9 std monotonic Instant: native clock and checked arithmetic ok",
                "r9 std proof: native 16",
            ) || !before("r9 std proof: native 16", "r9 std io error: ok")
                || !before("r9 std io error: ok", "stdprobe: exited")
                || if self.entropy_smoke {
                    !before(
                        "boot entropy: initialized, handoff cleared",
                        "r9 std and getrandom: seeded native entropy ok",
                    ) || !before(
                        "r9 std and getrandom: seeded native entropy ok",
                        "stdprobe-random-seeded: exited",
                    )
                } else {
                    !before(
                        "r9 std random: requesting secure entropy",
                        "r9 getrandom: unseeded rejected",
                    ) || !before(
                        "r9 getrandom: unseeded rejected",
                        "r9 secure randomness unavailable",
                    ) || !before("r9 secure randomness unavailable", "stdprobe-random: rejected")
                })
        {
            Some("native restricted std guest smoke did not complete".to_string())
        } else if self.std_smoke
            && (!before("mixed 1: stdmixed native", "mixed 2: stdmixed native")
                || !before("mixed 2: stdmixed native", "mixed 3: stdmixed native")
                || !before("mixed 3: stdmixed native", "stdmixed: exited")
                || !before("mixed 1: stdmixed failure", "mixed 2: stdmixed failure")
                || !before("mixed 2: stdmixed failure", "mixed 3: stdmixed failure")
                || !before("mixed 3: stdmixed failure", "stdmixed-failure: rejected")
                || lines
                    .iter()
                    .filter(|l| l.as_str() == "mixedstd: shared heap cross-reuse ok")
                    .count()
                    != 2
                || lines.iter().filter(|l| l.as_str() == "mixedstd: mixed fd reuse ok").count()
                    != 2
                || lines.iter().filter(|l| l.as_str() == "mixedstd: dtor").count() != 2)
        {
            Some("native mixed Rust/C++ std guest smoke did not complete".to_string())
        } else if self.std_smoke
            && (!before(
                "r9 actual AK Rust: native zone decommit/recommit, zeroed memory, secondary stack, Unicode decode, monotonic clock ok",
                "r9 actual libjs_abi: NaN-box tags, builtin ids, locations, helper-call and direct-getter descriptors ok (no JS executed)",
            ) || !before(
                "r9 actual libjs_abi: NaN-box tags, builtin ids, locations, helper-call and direct-getter descriptors ok (no JS executed)",
                "stdak: exited",
            ))
        {
            Some("actual AK/Rust + libjs_abi native guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibJS parser: Unicode identifiers, function/class/template/await AST and diagnostics ok (no JS execution)",
                "stdak: exited",
            )
        {
            Some("actual LibJS parser guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibGC Rust: aligned 32 GiB sparse region, protected guards, block pool and real card table ok",
                "stdak: exited",
            )
        {
            Some("actual LibGC Rust region guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibIPC C++: data wire round-trip and malformed input ok",
                "stdipc: exited",
            )
        {
            Some("actual LibIPC data-wire guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibGfx Color and generated geometry codecs: CSS, luminance, wire and malformed input ok",
                "stdipc: exited",
            )
        {
            Some("actual LibGfx Color/geometry codec guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibWebCommon PixelUnits wire: raw CSS/device pixels, generated codecs, truncated input ok",
                "stdipc: exited",
            )
        {
            Some("actual LibWebCommon PixelUnits wire guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibCompress Rust: Brotli, zlib, deflate and gzip streaming, bounded output, independent fixtures and malformed input ok",
                "stdak: exited",
            )
        {
            Some("actual LibCompress Rust guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibWeb HTML tokenizer: tags, attributes, incremental entities, malformed-reference recovery ok (standalone names)",
                "stdak: exited",
            )
        {
            Some("actual LibWeb HTML tokenizer guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibWeb HTML tree construction: upstream foster/text/sibling cases, insertion modes, adoption agency, active formatting, quirks, template/shadow, foreign content ok (native DOM host fixture, no script/layout)",
                "stdak: exited",
            )
        {
            Some("actual LibWeb HTML tree construction guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibWeb CSS lexer: preprocessing, escaped identifiers, dimensions, percentages, hash, string, URL, malformed tokens and Infra whitespace ok",
                "stdak: exited",
            )
        {
            Some("actual LibWeb CSS lexer guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibGfx PNG encoder: RGBA/BGRA stride, alpha, readback and rejected writes ok",
                "stdak: exited",
            )
        {
            Some("actual LibGfx PNG encoder guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibGfx Rust geometry: clipping, affine and 4x4 inverse, rounded corners and color ok",
                "stdak: exited",
            )
        {
            Some("actual LibGfx geometry guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibGfx Rust filter: genuine data codec, graph bounds, depth and malformed inputs ok",
                "stdak: exited",
            )
        {
            Some("actual LibGfx filter guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibGfx Path: strict wire, shape bounds, hit test and measure ok",
                "stdak: exited",
            )
        {
            Some("actual LibGfx Path guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibCompositing tape: builder, independent record, strict path and malformed input ok",
                "stdak: exited",
            )
        {
            Some("actual LibCompositing tape guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibCompositing animation: timing, easing, sampling, wire and invalid data ok",
                "stdak: exited",
            )
        {
            Some("actual LibCompositing animation guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibCompositing visual context: world transforms, clip/effect tree and strict wire ok",
                "stdak: exited",
            )
        {
            Some("actual LibCompositing visual context guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual C++ Path FFI: native decoded contours and lifetime ok",
                "stdgfx: exited",
            )
        {
            Some("actual LibGfx Path FFI guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual Skia runtime: immediate executor, semaphore fast path and unsupported child aborts ok",
                "stdgfx: exited",
            )
        {
            Some("actual Skia restricted runtime guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual SkSL numeric: pinned classic-locale reference and bounded format failure ok",
                "stdgfx: exited",
            )
        {
            Some("actual SkSL numeric guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual replay: bounded variable surface, clip and stride guards ok",
                "r9 actual upstream LibCompositing replay + SkCanvas native full clip/translate/paint/PNG pixel readback ok",
            )
        {
            Some("bounded native replay surface guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual upstream LibCompositing replay + SkCanvas native full clip/translate/paint/PNG pixel readback ok",
                "stdgfx: exited",
            )
        {
            Some("actual native LibCompositing replay guest smoke did not complete".to_string())
        } else if self.std_smoke
            && (!before(
                "r9 native surface reader 9P: typed metadata, exact partial reads, stale generation and lease cleanup ok",
                "r9 actual compositor 9P: delegated process, frame commit, immutable pixel/PNG leases, lazy PNG and busy retry ok",
            ) || !before(
                "r9 compositor atomic commit: rejected valid wire tape leaves both retained frames, directory and event sequence unchanged ok",
                "r9 actual compositor 9P: delegated process, frame commit, immutable pixel/PNG leases, lazy PNG and busy retry ok",
            ) || (self.entropy_smoke
                && !before(
                    "r9 compositor multi-font 9P: two scoped IDs, distinct sizes, missing and unused resources rejected, pixels equal ok",
                    "r9 actual compositor 9P: delegated process, frame commit, immutable pixel/PNG leases, lazy PNG and busy retry ok",
                ))
                || (!self.entropy_smoke
                    && !before(
                        "r9 compositor font server: entropy gate rejected before font realization",
                        "r9 compositor font 9P: unseeded resource rejected before font realization",
                    ))
                || !before(
                    "r9 compositor event 9P: broadcast, flush, clunk, bounded gap and terminal EOF ok",
                    if self.entropy_smoke {
                        "r9 compositor font 9P: typed resource create, staged font bytes, foreign reference rejection and detached glyph pixels ok"
                    } else {
                        "r9 compositor font 9P: unseeded resource rejected before font realization"
                    },
                )
                || !before(
                    if self.entropy_smoke {
                        "r9 compositor font 9P: typed resource create, staged font bytes, foreign reference rejection and detached glyph pixels ok"
                    } else {
                        "r9 compositor font 9P: unseeded resource rejected before font realization"
                    },
                    "r9 actual compositor 9P: delegated process, frame commit, immutable pixel/PNG leases, lazy PNG and busy retry ok",
                )
                || !before(
                    "r9 actual compositor 9P: delegated process, frame commit, immutable pixel/PNG leases, lazy PNG and busy retry ok",
                    "stdgfx: exited",
                ))
        {
            Some("native trusted compositor frame guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual HarfBuzz OpenType: memory font, GSUB ligature and native glyph advances ok",
                "stdgfx: exited",
            )
        {
            Some("actual native HarfBuzz OpenType guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibGfx font containers: WOFF/WOFF2 decoded SFNT and bounded owned output ok",
                "stdgfx: exited",
            )
        {
            Some("actual native font container guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual HarfBuzz glyph outlines + Skia font raster: metrics, antialias coverage and PNG readback ok",
                "stdgfx: exited",
            )
        {
            Some("actual native font raster guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual LibGfx Font and FrozenFontListRef: Fira metrics, cache and final release ok"
                } else {
                    "r9 actual LibGfx Font and FrozenFontListRef: unseeded rejected before font construction"
                },
                "stdgfx: exited",
            )
        {
            Some("native fontsrv actual font cascade guest proof did not complete".to_string())
        } else if self.std_smoke
            && (!before(
                "r9 actual fontsrv JetStream lifecycle: negotiation, partial walks, open modes, directory boundaries, fid limit, clunk and reset ok",
                "r9 actual fontsrv: failed attach and mount drop delegated transport, child reaped ok",
            ) || !before(
                "r9 actual fontsrv: failed attach and mount drop delegated transport, child reaped ok",
                "r9 actual classic fontsrv: native separate JetStream 9P service/client, read-only glyph files, partial reads, metrics, pixels and teardown ok",
            ))
        {
            Some("native fontsrv lifecycle or failed-mount cleanup did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual classic fontsrv: native separate JetStream 9P service/client, read-only glyph files, partial reads, metrics, pixels and teardown ok",
                "stdgfx: exited",
            )
        {
            Some("classic native fontsrv guest service/client did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual CSS parser: typed properties, selector specificity and recovery ok"
                } else {
                    "r9 actual CSS parser: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native CSS parser guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual selector evaluator: parsed DOM and CSS, ordinary matches and unsupported refusal ok"
                } else {
                    "r9 actual selector evaluator: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native selector evaluator guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual CSS longhand cascade: matched declarations, priority and rollback ok"
                } else {
                    "r9 actual CSS longhand cascade: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native CSS longhand cascade guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual CSS length computation: typed cascade winners, unit and viewport dependency ok"
                } else {
                    "r9 actual CSS length computation: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native CSS length computation guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual CSS math: composed lengths and deferred percentage basis ok"
                } else {
                    "r9 actual CSS math: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native CSS math guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual CSS colors: parsed winners, color functions and contextual color ok"
                } else {
                    "r9 actual CSS colors: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native CSS colors guest smoke did not complete".to_string())
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual CSS cascade paint: computed values, native replay and PNG pixel readback ok"
                } else {
                    "r9 actual CSS cascade paint: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines.iter().any(|line| line.starts_with("r9 guest-png css-cascade-paint "))))
        {
            Some("actual native CSS cascade paint guest smoke did not complete or ran without entropy".to_string())
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual CSS box model paint: computed margin/border/padding geometry, native replay and PNG pixel readback ok"
                } else {
                    "r9 actual CSS cascade paint: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines.iter().any(|line| line.starts_with("r9 guest-png css-box-model-paint "))))
        {
            Some("actual native CSS box model paint guest smoke did not complete or ran without entropy".to_string())
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual CSS layout primitives: replaced sizing and writing-mode geometry through replay and PNG ok"
                } else {
                    "r9 actual CSS layout primitives: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines
                    .iter()
                    .any(|line| line.starts_with("r9 guest-png css-layout-primitives "))))
        {
            Some("actual native CSS layout primitives guest smoke did not complete or ran without entropy".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained CSS sizing: live cloned handles and lazy percentage/calc reads ok"
                } else {
                    "r9 actual retained CSS sizing: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual retained native CSS sizing guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained sizing group: upstream publication, sharing, clone and release ok"
                } else {
                    "r9 actual retained sizing group: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual retained sizing group guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual layout column: slot generations, retained sizing and snapshot isolation ok"
                } else {
                    "r9 actual layout column: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native layout column guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual layout shape writes: forked rows, retained values and dirty chunk generations ok"
                } else {
                    "r9 actual layout shape writes: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native layout shape writes guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual layout box generation: cascaded display, principal kinds and insertion facts ok"
                } else {
                    "r9 actual layout box generation: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native layout box generation guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained surround style group: auto, mixed bases, sharing and retained values ok"
                } else {
                    "r9 actual retained surround style group: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained surround style group guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained box style group: display, column width and trailing slots ok"
                } else {
                    "r9 actual retained box style group: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native retained box style group guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual style bit words: 24 cascade fields, enum roundtrip and flow ok"
                } else {
                    "r9 actual style bit words: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native style bit words guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained alignment group: flex, baseline, safe overflow and gap ok"
                } else {
                    "r9 actual retained alignment group: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained alignment style group guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained visual groups: border layout/paint equality and background ownership ok"
                } else {
                    "r9 actual retained visual groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained visual style groups guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained inherited groups: list-table and UI sharing and ownership ok"
                } else {
                    "r9 actual retained inherited groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained inherited style groups guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained content and anchor groups: generated facts and anchor lowering ok"
                } else {
                    "r9 actual retained content and anchor groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained content and anchor groups guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained text-reset and mask groups: original lowering and ownership ok"
                } else {
                    "r9 actual retained text-reset and mask groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained text-reset and mask groups guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained misc-layout group: appearance, breaks, outline, shape and gap rules ok"
                } else {
                    "r9 actual retained misc-layout group: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained misc-layout style group guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained SVG reset and interaction groups: original lowering and ownership ok"
                } else {
                    "r9 actual retained SVG reset and interaction groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native retained SVG reset and interaction groups guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained inherited SVG and text groups: original lowering and ownership ok"
                } else {
                    "r9 actual retained inherited SVG and text groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained inherited SVG and text groups guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained effects and animation groups: original lowering and ownership ok"
                } else {
                    "r9 actual retained effects and animation groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained effects and animation groups guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained transform group: original matrices, percentage axes and ownership ok"
                } else {
                    "r9 actual retained transform group: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native retained transform group guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual retained grid group: indexed tracks, areas, placements and ownership ok"
                } else {
                    "r9 actual retained grid group: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native retained grid group guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual layout axis equation and collapsed margins: parsed auto, percent, overflow and quirks ok"
                } else {
                    "r9 actual layout axis equation and collapsed margins: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native layout axis equation and margin collapse guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual layout box alignment: upstream cases, real payload, safe overflow and fixed-point shares ok"
                } else {
                    "r9 actual layout box alignment: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native layout box alignment guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual complete GroupValueLayout: all longhands, 68 retained handles and 22 groups ok"
                } else {
                    "r9 actual complete GroupValueLayout: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native complete computed longhand layout guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual complete native default group allocation: all 22 payloads clone and release"
                } else {
                    "r9 actual complete native default group allocation: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native complete default computed group allocation guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual custom property store: parsed values, inheritance, bounded chains and overlay ownership ok"
                } else {
                    "r9 actual custom property store: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native custom property store guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual group value facts: retained currentcolor sources, exact dependency reads and equality ok"
                } else {
                    "r9 actual group value facts: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native computed group value facts guest smoke did not complete".to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual StyleGroups: shared sets, rare facts, custom environment and copy-on-write ok"
                } else {
                    "r9 actual StyleGroups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native StyleGroups shared-set guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual StyleGroups upstream writer and ownership tests: four passed"
                } else {
                    "r9 actual StyleGroups upstream writer and ownership tests: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native upstream style writer guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual GroupValuesWriter: parsed typed values, fit-content sentinel and restored seed ok"
                } else {
                    "r9 actual GroupValuesWriter: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native computed typed-value writer guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual descriptor GroupBuilder: real computed effects, masks and parent sharing ok"
                } else {
                    "r9 actual descriptor GroupBuilder: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native descriptor group builder guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual descriptor retained groups: content, mask and repeating background clip ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native retained descriptor groups guest smoke did not complete".to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual descriptor inherited SVG and text: canonical values and ownership ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native inherited SVG/text descriptor builders did not complete".to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual descriptor list, anchor and animation groups: canonical values and ownership ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native list, anchor and animation descriptor builders did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual transform and grid table builders: native lowering, sharing and ownership ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native transform and grid table builders did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual text/SVG reset and static interaction table builders: lowering, constraints and ownership ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some(
                "actual native text/SVG reset and static interaction builders did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual inherited UI table builder: resolved colors, scheme and ownership ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native inherited UI table builder did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual misc layout table builder: canonical values and origin facts ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native misc layout table builder did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual surround table builder: canonical inset, margin and padding ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native surround table builder did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual alignment table builder: canonical flex scalars and alignment ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native alignment table builder did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual box table builder: canonical display, column and containment ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native box table builder did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual border table builder: computed and used widths, radii and sharing ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native border table builder did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual scalar style computation: snapped widths and normalized corners ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native scalar style computation did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual font table builder: measured local font, canonical values, sharing and release ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native font table builder did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual unified full style assembly: 22 groups, real local font and canonical readback ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native full style assembly did not complete".to_string())
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual wrapped document tree: retained fragments, recursive auto height and native replay ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines
                    .iter()
                    .any(|line| line.starts_with("r9 guest-png css-document-wrapped-tree "))))
        {
            Some("wrapped document tree did not complete or ran without entropy".to_string())
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual document tree: nested auto blocks, inherited text and native replay ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines.iter().any(|line| line.starts_with("r9 guest-png css-document-tree "))))
        {
            Some("actual document tree did not complete or ran without entropy".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual document style tree: preorder, inherited winners, reset and retained font ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual document style tree did not complete".to_string())
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual wrapped text flow: upstream break opportunities, retained fragments and native replay ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines
                    .iter()
                    .any(|line| line.starts_with("r9 guest-png css-wrapped-text-flow "))))
        {
            Some("actual wrapped text flow did not complete or ran without entropy".to_string())
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual integrated text flow: auto blocks, retained lines and glyph emission ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines
                    .iter()
                    .any(|line| line.starts_with("r9 guest-png css-integrated-text-flow "))))
        {
            Some("actual integrated text flow did not complete or ran without entropy".to_string())
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual DOM text lines: original shaping, line metrics and native glyph replay ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines.iter().any(|line| line.starts_with("r9 guest-png css-dom-text-lines "))))
        {
            Some(
                "actual DOM text guest rendering did not complete or ran without entropy"
                    .to_string(),
            )
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual sibling block flow: collapsed margins, native replay and PNG ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines
                    .iter()
                    .any(|line| line.starts_with("r9 guest-png css-sibling-block-flow "))))
        {
            Some(
                "actual sibling block flow guest rendering did not complete or ran without entropy"
                    .to_string(),
            )
        } else if self.std_smoke
            && (!before(
                if self.entropy_smoke {
                    "r9 actual retained layout cells: min-max geometry, native replay and PNG ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            ) || (!self.entropy_smoke
                && lines
                    .iter()
                    .any(|line| line.starts_with("r9 guest-png css-retained-layout-cells "))))
        {
            Some("actual retained layout cells guest rendering did not complete or ran without entropy".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual computed style view: borrowed layout inputs and block alignment ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native computed style view did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual unified nonfont style assembly: original dispatch, table readback and sharing ok"
                } else {
                    "r9 actual descriptor retained groups: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual unified native nonfont style assembly did not complete".to_string())
        } else if self.std_smoke
            && !before(
                if self.entropy_smoke {
                    "r9 actual inherited computed values: parsed DOM ancestors, CSS-wide keywords and unresolved refusal ok"
                } else {
                    "r9 actual inherited computed values: unseeded rejected before parsing"
                },
                "stdgfx: exited",
            )
        {
            Some("actual native inherited computed values guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual SkSurface/SkCanvas native full clip/translate/paint/PNG pixel readback ok",
                "stdgfx: exited",
            )
        {
            Some("actual native SkCanvas guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual Skia CPU raster: native solid fill, source-over, odd-width tail, padding and PNG readback ok",
                "stdgfx: exited",
            )
        {
            Some("actual native Skia CPU raster guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual C++ PNGWriter: Bitmap, generated Rust FFI, decoded pixels, metadata and native close ok",
                "stdgfx: exited",
            )
        {
            Some("actual C++ PNGWriter guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibUnicode Rust: ICU4X calendar conversions and ASCII identifier properties ok",
                "stdak: exited",
            )
        {
            Some("actual LibUnicode Rust guest smoke did not complete".to_string())
        } else if self.std_smoke
            && (!before(
                "r9 actual LibURL Rust: IDNA, IPv4, IPv6 and invalid hosts ok",
                "stdak: exited",
            ) || if self.entropy_smoke {
                !before(
                    "r9 actual LibURL Rust: IDNA, IPv4, IPv6 and invalid hosts ok",
                    "r9 actual LibURL Rust: seeded unique opaque origins ok",
                ) || !before(
                    "r9 actual LibURL Rust: seeded unique opaque origins ok",
                    "stdak: exited",
                ) || has("r9 actual LibURL Rust: unseeded opaque origin rejected")
            } else {
                !before(
                    "r9 actual LibURL Rust: IDNA, IPv4, IPv6 and invalid hosts ok",
                    "r9 actual LibURL Rust: requesting unseeded opaque origin",
                ) || !before(
                    "r9 actual LibURL Rust: requesting unseeded opaque origin",
                    "r9 actual LibURL Rust: CSPRNG failure confirmed",
                ) || !before(
                    "r9 actual LibURL Rust: CSPRNG failure confirmed",
                    "r9 actual LibURL Rust: unseeded opaque origin rejected",
                ) || !before(
                    "r9 actual LibURL Rust: unseeded opaque origin rejected",
                    "stdak: exited",
                ) || has("r9 actual LibURL Rust: seeded unique opaque origins ok")
            })
        {
            Some("actual LibURL Rust guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibHTTP Rust: header callbacks, framing and range FFI ok",
                "stdak: exited",
            )
        {
            Some("actual LibHTTP Rust guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 native HTTP framing: strict incremental fixed, chunked, EOF, metadata and bounds ok",
                "stdhttp: exited",
            )
        {
            Some("native HTTP framing guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibHTTP C++ core and Header/HeaderList: is_token via libhttp_rust, quoted-string, method, status, structured fields, header list append/get/set/combine/sort, extract length/values, forbidden headers, range and IPC header codec ok",
                "stdhttp: exited",
            )
        {
            Some(
                "actual LibHTTP C++ core and Header/HeaderList guest smoke did not complete"
                    .to_string(),
            )
        } else if self.std_smoke
            && !before(
                "r9 actual LibTextCodec C++ wrappers: Decoder/Encoder over libtextcodec_rust, BOM sniff, Shift_JIS, isomorphic encode/decode ok",
                "stdtextcodec: exited",
            )
        {
            Some("actual LibTextCodec C++ wrapper guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibTextCodec Rust/C++ FFI: Shift_JIS callbacks and streaming ok",
                "stdcodec: exited",
            )
        {
            Some("actual LibTextCodec mixed guest smoke did not complete".to_string())
        } else if self.std_smoke
            && !before(
                "r9 actual LibGC Rust/C++ generated FFI: descriptor, pool and card table ok",
                "stdcodec: exited",
            )
        {
            Some("actual LibGC generated FFI guest smoke did not complete".to_string())
        } else if !before("cabi: static TLS exec reset ok", "cabi: static TLS fork and exec ok")
            || !before("cabi: static TLS fork and exec ok", "cabi: shared Rust/C/C++ heap ok")
        {
            Some("static ELF TLS guest smoke did not complete".to_string())
        } else if !before(
            "cabi: foreign TP refused, pthread exits leave wait queue to real children ok",
            "cabi: shared Rust/C/C++ heap ok",
        ) {
            Some("the pthread wait-queue guest smoke did not complete".to_string())
        } else if !before(
            "cabi: shared Rust/C/C++ heap ok",
            "cabi: C++ string, stdio, math and native monotonic clock ok",
        ) {
            Some("the shared native heap smoke did not complete".to_string())
        } else if !before(
            "cabi: native file stdio ok",
            "cabi: C++ string, stdio, math and native monotonic clock ok",
        ) {
            Some("the native file stdio smoke did not complete".to_string())
        } else if !before(
            "cabi: pipe2 CLOEXEC closed on exec, plain pipe survived ok",
            "cabi: fd open flags ok",
        ) || !before("cabi: create CLOEXEC closed on exec ok", "cabi: fd open flags ok")
            || !before(
                "cabi: fd open flags ok",
                "cabi: C++ string, stdio, math and native monotonic clock ok",
            )
        {
            Some("the native fd open-flags smoke did not complete".to_string())
        } else if !before(
            "cabi: native environment ok",
            "cabi: C++ string, stdio, math and native monotonic clock ok",
        ) || !before(
            "cabi: C++ string, stdio, math and native monotonic clock ok",
            "cabi: shared C/C++ exit registry ok",
        ) || !before(
            "cabi: shared C/C++ exit registry ok",
            "cabi: explicit exit compiler destructor ok",
        ) || !before("cabi: explicit exit compiler destructor ok", "cabismoke: exited")
        {
            Some(
                "the native environment and shared exit registry smoke did not complete"
                    .to_string(),
            )
        } else if !before(
            "cabi: C++ string, stdio, math and native monotonic clock ok",
            "cabismoke: exited",
        ) || !before("cabismoke: exited", SHELL_OUTPUT[0])
        {
            Some("the C++ C ABI smoke did not complete".to_string())
        } else if !before("echo: exited", SHELL_OUTPUT[0]) {
            Some("the shell didn't run after echo".to_string())
        } else {
            None
        };
        match failure {
            None => {
                if self.std_smoke {
                    if !self.entropy_smoke && lines.iter().any(|line| fetched_capture_record(line))
                    {
                        return Err("unseeded fetched document unexpectedly rendered".into());
                    }
                    let captures = self
                        .fetched_shard
                        .captures(self.entropy_smoke)
                        .map(|name| guest_png_capture(&lines, name))
                        .collect::<Result<Vec<_>>>()?;
                    if self.entropy_smoke && self.fetched_shard != FetchedShard::Layout {
                        verify_color_reftest_captures(&lines, "color")?;
                        verify_color_reftest_captures(&lines, "hwb")?;
                        verify_color_reftest_captures(&lines, "oklch")?;
                    }
                    std::fs::create_dir_all(&screenshot_dir)?;
                    for (name, bytes) in
                        self.fetched_shard.captures(self.entropy_smoke).zip(captures)
                    {
                        let path = screenshot_dir.join(format!("{name}.png"));
                        if self.fetched_shard == FetchedShard::Layout && !fetched_capture_name(name)
                        {
                            if std::fs::read(&path)? != bytes {
                                return Err(format!(
                                    "common seeded PNG differs between shards: {name}"
                                )
                                .into());
                            }
                        } else {
                            std::fs::write(&path, bytes)?;
                        }
                        println!("guest PNG artifact: {}", path.display());
                    }
                    if self.fetched_shard == FetchedShard::Layout {
                        for name in required_guest_png_names(true) {
                            if !screenshot_dir.join(format!("{name}.png")).is_file() {
                                return Err(format!(
                                    "missing seeded PNG after both shards: {name}"
                                )
                                .into());
                            }
                        }
                    }
                }
                if self.network_smoke {
                    println!("genet udp peer smoke: ok (10 raw external UDP exchanges, ring wrap)");
                    println!(
                        "native /net/udp peer smoke: ok (10 independent guest userspace exchanges)"
                    );
                    println!("native /net/tcp peer smoke: ok (1600-byte request/response and EOF)");
                    println!(
                        "external /net readiness guest smoke: ok (delayed UDP/TCP, cancellation, EOF)"
                    );
                    println!(
                        "external browser fixture: ok (mounted /net/dns, external HTTP, body/title/event/history)"
                    );
                }
                println!("user thread pointer context guest smoke: ok (fork/yield/exec)");
                println!(
                    "rfmem shared-address-space thread guest smoke: ok (asm trampoline, shared counter, distinct stack/TP, immutable layout, exec detach, parent-exit-first)"
                );
                println!("pipe readiness guest smoke: ok (data/cancel/timeout/EOF)");
                println!("sleep deadline guest smoke: ok (overflow rejection and normal wake)");
                println!(
                    "loopback /net readiness guest smoke: ok (UDP wake, TCP accept/data/reset)"
                );
                println!(
                    "static ELF TLS guest smoke: ok (C++ constructor, fork, failed exec, exec reset)"
                );
                if self.std_smoke {
                    println!(
                        "native restricted std guest smoke: ok (argv, allocator, stdio error)"
                    );
                    println!(
                        "native mixed Rust/C++ std guest smoke: ok (constructors, argv, shared heap, destructors, status)"
                    );
                    println!(
                        "actual AK/Rust native guest smoke: ok (zone, secondary stack, Unicode decode, monotonic clock)"
                    );
                    println!(
                        "actual LibUnicode Rust guest smoke: ok (ICU4X calendars, ASCII identifier properties)"
                    );
                    println!(
                        "actual LibHTTP Rust guest smoke: ok (header callbacks, framing and ranges)"
                    );
                    println!(
                        "actual LibURL Rust guest smoke: ok (IDNA, IP hosts, opaque origin entropy)"
                    );
                    println!(
                        "actual LibJS parser guest smoke: ok (Unicode identifiers, AST, diagnostics; no JS execution)"
                    );
                    println!(
                        "actual LibGC Rust region guest smoke: ok (aligned reservation, guards, block pool, card table)"
                    );
                    println!(
                        "actual LibCompress Rust guest smoke: ok (four streaming formats, bounded output, malformed inputs)"
                    );
                    println!(
                        "actual LibWeb HTML tokenizer guest smoke: ok (standalone names, no DOM)"
                    );
                    println!(
                        "actual LibWeb HTML tree construction guest smoke: ok (native DOM host fixture; no script, style or layout)"
                    );
                    println!(
                        "actual LibWeb CSS lexer guest smoke: ok (tokens, preprocessing, real Infra helpers; no style computation)"
                    );
                    println!(
                        "actual LibIPC C++ data-wire guest smoke: ok (round-trip and malformed input)"
                    );
                    println!("actual LibGfx Color and generated geometry codec guest smoke: ok");
                    println!(
                        "actual LibGfx PNG encoding guest smoke: ok (pixel readback; no rasterization)"
                    );

                    println!("actual C++ PNGWriter native guest smoke: ok");
                    println!("actual native Skia raster pipeline: ok (solid fill, blend and PNG)");
                    println!("actual LibTextCodec mixed guest smoke: ok");
                    println!("actual LibGC generated FFI guest smoke: ok");
                    if self.entropy_smoke {
                        println!(
                            "native secure entropy guest smoke: ok (boot seed, bounded reads, std and getrandom)"
                        );
                    } else {
                        println!(
                            "native unseeded entropy guest smoke: ok (getrandom error and std fails closed)"
                        );
                    }
                }
                println!(
                    "native VM region guest smoke: ok (reserve, protect, commit, private fork, exec, release)"
                );
                println!("shared native heap guest smoke: ok (Rust/C/C++)");
                println!("native file stdio guest smoke: ok");
                println!("native environment and shared C/C++ exit registry guest smoke: ok");
                println!("C ABI guest smoke: ok (C++ caller, native Plan 9 clock and stdio)");
                println!("smoke test: ok");
                Ok(())
            }
            Some(why) => {
                for l in &lines {
                    println!("{l}");
                }
                Err(format!("smoke test failed: {why}").into())
            }
        }
    }
}

struct ExpandStep {
    arch: Arch,
    profile: Profile,
    verbose: bool,
}

impl ExpandStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let arch = Arch::from(matches);
        let profile = Profile::from(matches);
        let verbose = verbose(matches);

        Self { arch, profile, verbose }
    }

    fn run(self) -> Result<()> {
        let user_bin = build_user(self.arch, self.profile, self.verbose)?;
        let mut cmd = Command::new(cargo());
        cmd.current_dir(workspace());
        set_user_bin(&mut cmd, &user_bin);
        cmd.arg("rustc");
        cmd.arg("-Z").arg("build-std=core,alloc");
        cmd.arg("-Z").arg("json-target-spec");
        cmd.arg("-p").arg(self.arch.to_string().to_lowercase());
        cmd.arg("--target").arg(format!("lib/{}.json", self.arch.target()));
        cmd.arg("--");
        cmd.arg("-Z").arg("unpretty=expanded");
        if self.profile == Profile::Release {
            cmd.arg("--release");
        }
        if self.verbose {
            println!("Executing {cmd:?}");
        }
        let status = annotated_status(&mut cmd)?;
        if !status.success() {
            return Err("build kernel failed".into());
        }
        Ok(())
    }
}

struct KasmStep {
    arch: Arch,
    profile: Profile,
    verbose: bool,
}

impl KasmStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let arch = Arch::from(matches);
        let profile = Profile::from(matches);
        let verbose = verbose(matches);

        Self { arch, profile, verbose }
    }

    fn run(self) -> Result<()> {
        let user_bin = build_user(self.arch, self.profile, self.verbose)?;
        let mut cmd = Command::new(cargo());
        cmd.current_dir(workspace());
        set_user_bin(&mut cmd, &user_bin);
        cmd.arg("rustc");
        cmd.arg("-Z").arg("build-std=core,alloc");
        cmd.arg("-Z").arg("json-target-spec");
        cmd.arg("-p").arg(self.arch.to_string().to_lowercase());
        cmd.arg("--target").arg(format!("lib/{}.json", self.arch.target()));
        cmd.arg("--").arg("--emit").arg("asm");
        if self.profile == Profile::Release {
            cmd.arg("--release");
        }
        if self.verbose {
            println!("Executing {cmd:?}");
        }
        let status = annotated_status(&mut cmd)?;
        if !status.success() {
            return Err("build kernel failed".into());
        }
        Ok(())
    }
}

/// Run tests for the current host toolchain.
struct TestStep {
    json_output: bool,
    verbose: bool,
}

impl TestStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let json_output = matches.get_flag("json");
        let verbose = verbose(matches);

        Self { json_output, verbose }
    }

    fn run(self) -> Result<()> {
        // The host ELF tests validate images emitted for both guest targets.
        let user_bin = build_user(Arch::Aarch64, Profile::Debug, self.verbose)?;
        let x86_user_bin = build_user(Arch::X86_64, Profile::Debug, self.verbose)?
            .ok_or("missing x86-64 user programs for ELF tests")?;

        let mut all_cmd_args = Vec::new();

        all_cmd_args.push(vec![
            "test".to_string(),
            "--package".to_string(),
            "port".to_string(),
            "--lib".to_string(),
        ]);

        let rustup_state = RustupState::new();

        let arch = std::env::consts::ARCH;
        if let Some(target) = rustup_state.std_supported_target(arch) {
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                arch.to_string(),
                "--bins".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // echo's logic is a library, tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "echo".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // bind's flag parsing is a library, tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "bind".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // unmount's argument parsing is a library, tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "unmount".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // rm's argument parsing is a library, tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "rm".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // mount's argument parsing is a library, tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "mount".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // sleep's argument parsing is a library, tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "sleep".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // factor's factorization is a library, tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "factor".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // The shell's word splitting and program search are a library,
            // tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "sh".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // ladybird's tab file system is a library, tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "ladybird".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // ndb/dns's packet validation and 9P fid semantics.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "ndbdns".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // The fixture servers' DNS answers are a library, tested
            // on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "fixture".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // The user library's parsing and math are tested on the host.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "r9-libc".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // The C ABI clock parser is exercised with host boundary cases.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "r9-cabi".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            // libmemdraw's channel descriptors, scanline sizing and
            // image addressing are host oracle tests (#421); the
            // crate must be named explicitly here or `cargo xtask
            // test` — and therefore PR CI — never runs them.
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "r9-memdraw".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
            all_cmd_args.push(vec![
                "test".to_string(),
                "--package".to_string(),
                "r9-surface".to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
        }

        for cmd_args in all_cmd_args {
            let mut cmd = Command::new(cargo());
            cmd.current_dir(workspace());
            set_user_bin(&mut cmd, &user_bin);
            cmd.env("R9_USER_BIN_X86_64", &x86_user_bin);

            cmd.args(cmd_args);
            if self.json_output {
                cmd.arg("--message-format=json").arg("--quiet");
            }

            if self.verbose {
                println!("Executing {cmd:?}");
            }
            let status = annotated_status(&mut cmd)?;
            if !status.success() {
                return Err("test failed".into());
            }
        }
        Ok(())
    }
}

struct ClippyStep {
    arch: Arch,
    config: Configuration,
    profile: Profile,
    semihosting: bool,
    network_smoke: bool,
    std_smoke: bool,
    input_smoke: bool,
    verbose: bool,
}

impl ClippyStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let arch = Arch::from(matches);
        let config = load_config(arch, matches);
        let profile = Profile::from(matches);
        let semihosting = semihosting(matches);
        let network_smoke = network_smoke(matches);
        let std_smoke = std_smoke(matches);
        let input_smoke = input_smoke(matches);
        let verbose = verbose(matches);

        Self { arch, config, profile, semihosting, network_smoke, std_smoke, input_smoke, verbose }
    }

    fn run(self) -> Result<()> {
        if self.input_smoke && self.arch != Arch::X86_64 {
            return Err("input-smoke requires x86-64".into());
        }
        if self.std_smoke && (self.arch != Arch::Aarch64 || !self.semihosting) {
            return Err("std-smoke requires aarch64 and semihosting".into());
        }
        if self.network_smoke && (self.arch != Arch::Aarch64 || !self.semihosting) {
            return Err("network-smoke requires aarch64 and semihosting".into());
        }
        if self.semihosting && self.arch != Arch::Aarch64 {
            return Err("clippy: only aarch64 has semihosting".into());
        }

        // The aarch64 kernel embeds user programs, so they're built first.
        let user_bin = build_user(self.arch, self.profile, self.verbose)?;

        let mut cmd = Command::new(cargo());
        cmd.arg("clippy");
        set_user_bin(&mut cmd, &user_bin);
        if self.std_smoke {
            let probe = build_std_probe(true, self.verbose)?;
            cmd.env("R9_MIXED_PROBE", probe.with_file_name("stdmixed"));
            cmd.env("R9_AK_PROBE", probe.with_file_name("stdak"));
            cmd.env("R9_TEXTCODEC_PROBE", probe.with_file_name("stdcodec"));
            cmd.env("R9_IPC_PROBE", build_ipc_probe(&user_bin, &probe, self.verbose)?);
            cmd.env("R9_HTTP_PROBE", build_http_probe(&probe, self.verbose)?);
            cmd.env("R9_TEXTCODEC_CPP_PROBE", build_textcodec_probe(&probe, self.verbose)?);
            cmd.env("R9_GFX_PROBE", probe.with_file_name("stdgfx"));
            cmd.env("R9_FONTSRV_PROBE", probe.with_file_name("fontsrv"));
            cmd.env("R9_STD_PROBE", probe);
            cmd.arg("--features").arg("aarch64/std-smoke");
        }

        apply_to_clippy_step(&mut cmd, &self.config);

        cmd.current_dir(workspace());
        cmd.arg("--workspace");
        exclude_other_arches(self.arch, &mut cmd);
        // The user crates are aarch64 programs, linted with the aarch64 kernel.
        if self.arch != Arch::Aarch64 {
            exclude_user(&mut cmd);
        } else {
            // Include the fixture-only Rust cross-ABI heap probe in lint.
            cmd.arg("--features").arg("r9-cabi/guest-test");
        }
        if self.semihosting {
            cmd.arg("--features").arg("aarch64/semihosting");
        }
        if self.network_smoke {
            cmd.arg("--features").arg("aarch64/network-smoke");
        }
        if self.input_smoke {
            cmd.arg("--features").arg("x86_64/input-smoke");
        }
        if self.profile == Profile::Release {
            cmd.arg("--release");
        }
        cmd.arg("--").arg("-Dwarnings");
        if self.verbose {
            println!("Executing {cmd:?}");
        }
        let status = annotated_status(&mut cmd)?;
        if !status.success() {
            return Err("clippy failed".into());
        }
        Ok(())
    }
}

/// Run check for all packages for all relevant toolchains.
/// This assumes that the <arch>-unknown-linux-gnu toolchain has been installed
/// for any arch we care about.
struct CheckStep {
    json_output: bool,
    verbose: bool,
}

impl CheckStep {
    fn new(matches: &clap::ArgMatches) -> Self {
        let json_output = matches.get_flag("json");
        let verbose = verbose(matches);

        Self { json_output, verbose }
    }

    fn run(self) -> Result<()> {
        // To run check for bins and lib we use the default toolchain, which has
        // been set to the OS-independent arch toolchain in each Cargo.toml file.
        // The same applies to tests and benches for non-arch-specific lib packages.
        let bins_lib_package_cmd_args = vec![
            vec![
                "check".to_string(),
                "--package".to_string(),
                "aarch64".to_string(),
                "--bins".to_string(),
            ],
            vec![
                "check".to_string(),
                "--package".to_string(),
                "riscv64".to_string(),
                "--bins".to_string(),
            ],
            vec![
                "check".to_string(),
                "--package".to_string(),
                "x86_64".to_string(),
                "--bins".to_string(),
            ],
            vec![
                "check".to_string(),
                "--package".to_string(),
                "port".to_string(),
                "--lib".to_string(),
                "--tests".to_string(),
                "--benches".to_string(),
            ],
            vec![
                "check".to_string(),
                "--package".to_string(),
                "r9-sys".to_string(),
                "--lib".to_string(),
            ],
        ];
        let user_lib_cmd_args = USER_LIBS.map(|p| {
            // Explicit target avoids Cargo's per-package-target resolver
            // failing to activate the C ABI's target-only libc dependency.
            vec![
                "check".to_string(),
                "--package".to_string(),
                p.to_string(),
                "--lib".to_string(),
                "--target".to_string(),
                "aarch64-unknown-none".to_string(),
            ]
        });
        let user_program_cmd_args = USER_PROGRAMS.map(|p| {
            vec!["check".to_string(), "--package".to_string(), p.to_string(), "--bins".to_string()]
        });

        // port's ELF tests, and the aarch64 kernel, embed user programs.
        let user_bin = build_user(Arch::Aarch64, Profile::Debug, self.verbose)?;

        let rustup_state = RustupState::new();

        // However, running check for tests and benches in arch packages requires
        // that we use a toolchain with `std`, so we need an OS-specific toolchain.
        // If the arch matches that of the current toolchain, then that will be used
        // for check.  Otherwise we'll always default to <arch>-unknown-linux-gnu.
        let mut benches_tests_package_cmd_args = Vec::new();

        for arch in ["aarch64", "riscv64", "x86_64"] {
            let Some(target) = rustup_state.std_supported_target(arch) else {
                continue;
            };

            benches_tests_package_cmd_args.push(vec![
                "check".to_string(),
                "--package".to_string(),
                arch.to_string(),
                "--tests".to_string(),
                "--benches".to_string(),
                "--target".to_string(),
                target.to_string(),
            ]);
        }

        let all_cmd_args = [
            bins_lib_package_cmd_args,
            user_lib_cmd_args.to_vec(),
            user_program_cmd_args.to_vec(),
            benches_tests_package_cmd_args,
        ];
        for cmd_args in all_cmd_args.concat() {
            let mut cmd = Command::new(cargo());
            set_user_bin(&mut cmd, &user_bin);
            cmd.args(cmd_args);
            if self.json_output {
                cmd.arg("--message-format=json").arg("--quiet");
            }
            cmd.current_dir(workspace());

            if self.verbose {
                println!("Executing {cmd:?}");
            }
            let status = annotated_status(&mut cmd)?;
            if !status.success() {
                return Err("check failed".into());
            }
        }
        Ok(())
    }
}

struct CleanStep {}

impl CleanStep {
    fn new() -> Self {
        Self {}
    }

    fn run(self) -> Result<()> {
        let mut cmd = Command::new(cargo());
        cmd.current_dir(workspace());
        cmd.arg("clean");
        let status = annotated_status(&mut cmd)?;
        if !status.success() {
            return Err("clean failed".into());
        }
        Ok(())
    }
}

fn workspace() -> PathBuf {
    Path::new(&env!("CARGO_MANIFEST_DIR")).ancestors().nth(1).unwrap().to_path_buf()
}

/// The user libraries and programs. The kernel and port's tests embed these
/// programs after building them for the guest.
const USER_LIBS: [&str; 4] = ["r9-libc", "r9-cabi", "r9-memdraw", "r9-surface"];
const USER_PROGRAMS: [&str; 18] = [
    "bind", "cat", "chmod", "echo", "elftest", "exectest", "exportfs", "factor", "fixture",
    "ladybird", "ls", "mount", "ndbdns", "ps", "rm", "sh", "sleep", "unmount",
];

/// Build the user programs for `arch`, and return the directory they're in,
/// or None if `arch` has none.  This must run before anything that embeds
/// them is compiled, which finds them through R9_USER_BIN.
fn build_user(arch: Arch, profile: Profile, verbose: bool) -> Result<Option<PathBuf>> {
    let target = match arch {
        Arch::Aarch64 => "aarch64-unknown-none",
        Arch::X86_64 => "x86_64-unknown-none",
        Arch::Riscv64 => return Ok(None),
    };
    let ld = workspace().join("user/lib/user.ld");
    let mut cmd = Command::new(cargo());
    cmd.current_dir(workspace());
    cmd.arg("build");
    for p in USER_PROGRAMS {
        // The exec regression has AArch64-specific FP/SIMD checks.
        if p == "exectest" && arch != Arch::Aarch64 {
            continue;
        }
        cmd.arg("--package").arg(p);
    }
    if arch == Arch::Aarch64 {
        cmd.arg("--package").arg("r9-cabi").arg("--features").arg("r9-cabi/guest-test");
    }
    cmd.arg("--target").arg(target);
    if profile == Profile::Release {
        cmd.arg("--release");
    }
    // A static ET_EXEC image, laid out by the user linker script, with 4KiB
    // pages rather than lld's aarch64 default of 64KiB.
    cmd.arg("--config").arg(format!(
        "build.rustflags=['-C', 'relocation-model=static', '-C', 'link-arg=-T{}', '-C', \
         'link-arg=-zmax-page-size=4096']",
        ld.display()
    ));
    if verbose {
        println!("Executing {cmd:?}");
    }
    let status = annotated_status(&mut cmd)?;
    if !status.success() {
        return Err("build user programs failed".into());
    }
    let dir = workspace().join("target").join(target).join(profile.dir());
    if arch == Arch::Aarch64 {
        // The C++23 hello (#125, #146): clang + CMake against the same
        // native archive as cabismoke (one startup, one shared heap),
        // copied beside the Rust user programs so the kernel embeds it
        // as /bin/cxxhello.
        let out = workspace().join("target").join("cxxhello");
        let mut cmd = Command::new("sh");
        cmd.arg(workspace().join("tools/ladybird/build-hello.sh"))
            .arg(&out)
            .arg(dir.join("libr9_cabi.a"));
        if verbose {
            println!("Executing {cmd:?}");
        }
        if !annotated_status(&mut cmd)?.success() {
            return Err("build cxxhello failed (needs clang, lld, cmake)".into());
        }
        std::fs::copy(out.join("hello"), dir.join("cxxhello"))
            .map_err(|e| format!("copy cxxhello: {e}"))?;
        // akhello (#166): real pinned upstream Ladybird AK subset,
        // built by the same CMake project, embedded as /bin/akhello.
        std::fs::copy(out.join("akhello"), dir.join("akhello"))
            .map_err(|e| format!("copy akhello: {e}"))?;
        let mut cxx = Command::new("sh");
        cxx.arg(workspace().join("tools/ladybird/cabi/build-smoke.sh"))
            .arg(dir.join("libr9_cabi.a"))
            .arg(dir.join("cabismoke"));
        if verbose {
            println!("Executing {cxx:?}");
        }
        if !annotated_status(&mut cxx)?.success() {
            return Err("build cabismoke failed (needs clang and lld)".into());
        }
    }
    Ok(Some(dir))
}

/// Tell `cmd`'s compiles where the user programs are.
fn set_user_bin(cmd: &mut Command, user_bin: &Option<PathBuf>) {
    if let Some(dir) = user_bin {
        cmd.env("R9_USER_BIN", dir);
    }
}

fn exclude_user(cmd: &mut Command) {
    for c in USER_LIBS.iter().chain(&USER_PROGRAMS) {
        cmd.arg("--exclude").arg(c);
    }
}

/// Exclude architectures other than the one being built
fn exclude_other_arches(arch: Arch, cmd: &mut Command) {
    match arch {
        Arch::Aarch64 => {
            cmd.arg("--exclude").arg("riscv64");
            cmd.arg("--exclude").arg("x86_64");
        }
        Arch::Riscv64 => {
            cmd.arg("--exclude").arg("aarch64");
            cmd.arg("--exclude").arg("x86_64");
        }
        Arch::X86_64 => {
            cmd.arg("--exclude").arg("aarch64");
            cmd.arg("--exclude").arg("riscv64");
        }
    }
}

/// Annotates the error result with the calling binary's name.
fn annotated_status(cmd: &mut Command) -> Result<process::ExitStatus> {
    Ok(cmd.status().map_err(|e| format!("{}: {}", cmd.get_program().to_string_lossy(), e))?)
}

#[cfg(test)]
mod external_smoke_tests {
    use super::*;

    #[test]
    fn external_sequence_preserves_normal_smoke() {
        assert_eq!(smoke_input(false), SHELL_INPUT);
        assert_eq!(smoke_serve_output(false, false), SERVE_OUTPUT);
        let input = smoke_input(true);
        let output = smoke_serve_output(true, false);
        assert_eq!(input.len(), SHELL_INPUT.len() + 5);
        assert_eq!(output.len(), SERVE_OUTPUT.len() + 15);
        assert!(input.contains(&b"ndbdns 10.0.2.2 15354 &\r".as_slice()));
        assert!(
            input.contains(&b"echo http://external.r9.test:18081/ > /proc/tabs/1/url\r".as_slice())
        );
        assert!(output.contains(&"1 load http://external.r9.test:18081/"));
        assert!(output.contains(&"* http://external.r9.test:18081/"));
        assert_eq!(output.last(), SERVE_OUTPUT.last());
        let mut stripped = output;
        let at = stripped
            .iter()
            .position(|l| *l == "% echo http://external.r9.test:18081/ > /proc/tabs/1/url")
            .unwrap();
        stripped.drain(at..at + 15);
        let dns = stripped.iter().position(|l| *l == "% ndbdns 10.0.2.2 15354 &").unwrap();
        stripped[dns] = "% ndbdns 127.0.0.1 &";
        assert_eq!(stripped, SERVE_OUTPUT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aarch64_verbose_smoke_trace_is_explicit() {
        let mut qemu = QemuStep {
            arch: Arch::Aarch64,
            config: Configuration::load(
                workspace().join("aarch64/lib/config_default.toml").display().to_string(),
            ),
            profile: Profile::Debug,
            wait_for_gdb: false,
            kvm: false,
            dump_dtb: String::new(),
            semihosting: true,
            verbose: true,
            trace_interrupts: false,
        };
        let baseline = qemu.command(false).unwrap();
        let args =
            baseline.get_args().map(|s| s.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert!(!args.windows(2).any(|w| w == ["-d", "int"]));
        assert!(args.iter().any(|arg| arg == "enable=on,target=native"));
        qemu.trace_interrupts = true;
        let traced = qemu.command(false).unwrap();
        let traced_args =
            traced.get_args().map(|s| s.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(&traced_args[..args.len()], &args);
        assert_eq!(&traced_args[args.len()..], ["-d", "int"]);
        qemu.arch = Arch::X86_64;
        assert!(qemu.command(true).is_err());
    }

    #[test]
    fn publisher_lists_every_required_guest_capture() {
        // The privileged publisher does not check out or execute PR code.
        // Its explicit allowlist must match xtask's guest capture contract.
        let workflow = include_str!("../../.github/workflows/xtask.yml");
        let names = |declaration: &str| {
            let mut lines = workflow.lines().map(str::trim);
            assert!(lines.by_ref().any(|line| line == declaration), "missing capture allowlist");
            let mut list = Vec::new();
            loop {
                let line = lines.next().expect("unterminated capture allowlist");
                if line == ")" {
                    break;
                }
                assert_eq!(line.split_whitespace().count(), 1, "one capture name per line");
                list.push(line);
            }
            assert!(!lines.any(|line| line == declaration), "ambiguous publisher capture list");
            list
        };
        assert_eq!(names("framebuffer_images=("), ["framebuffer-rgb565-qmp", "surface-rgb565-qmp"]);
        let common = names("common_images=(");
        let mut seeded = common.clone();
        seeded.extend(names("seeded_images=("));
        for (mut actual, entropy) in [(common, false), (seeded, true)] {
            actual.sort_unstable();
            let mut expected: Vec<_> = required_guest_png_names(entropy).collect();
            expected.sort_unstable();
            assert_eq!(actual, expected, "exact publisher capture set");
        }
    }

    #[test]
    fn css_paint_capture_is_required_only_with_entropy() {
        assert_eq!(required_guest_png_names(false).count(), 9);
        assert_eq!(required_guest_png_names(true).count(), 55);
        assert!(!required_guest_png_names(false).any(|name| name == "compositor-multi-font-frame"));
        assert!(required_guest_png_names(true).any(|name| name == "compositor-multi-font-frame"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-fetched-compositor"));
        assert!(required_guest_png_names(true).any(|name| name == "css-fetched-compositor"));
        for name in [
            "css-fetched-multi-document",
            "css-fetched-multi-compositor",
            "css-fetched-color-input-document",
            "css-fetched-color-input-compositor",
            "css-fetched-color-ref-document",
            "css-fetched-color-ref-compositor",
            "css-fetched-hwb-input-document",
            "css-fetched-hwb-input-compositor",
            "css-fetched-hwb-ref-document",
            "css-fetched-hwb-ref-compositor",
            "css-fetched-oklch-input-document",
            "css-fetched-oklch-input-compositor",
            "css-fetched-oklch-ref-document",
            "css-fetched-oklch-ref-compositor",
            "css-fetched-ua-document",
            "css-fetched-ua-compositor",
            "css-fetched-fixed-document",
            "css-fetched-fixed-compositor",
            "css-fetched-boxes-document",
            "css-fetched-boxes-compositor",
            "css-fetched-borders-document",
            "css-fetched-borders-compositor",
            "css-fetched-margins-document",
            "css-fetched-margins-compositor",
            "css-fetched-sizing-document",
            "css-fetched-sizing-compositor",
            "css-fetched-minmax-document",
            "css-fetched-minmax-compositor",
            "css-fetched-auto-margins-document",
            "css-fetched-auto-margins-compositor",
            "css-fetched-aligned-document",
            "css-fetched-aligned-compositor",
        ] {
            assert!(!required_guest_png_names(false).any(|n| name == n));
            assert!(required_guest_png_names(true).any(|n| name == n));
        }
        assert!(!required_guest_png_names(false).any(|name| name == "compositor-glyph-frame"));
        assert!(required_guest_png_names(true).any(|name| name == "compositor-glyph-frame"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-fetched-document"));
        assert!(required_guest_png_names(true).any(|name| name == "css-fetched-document"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-document-wrapped-tree"));
        assert!(required_guest_png_names(true).any(|name| name == "css-document-wrapped-tree"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-document-tree"));
        assert!(required_guest_png_names(true).any(|name| name == "css-document-tree"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-wrapped-text-flow"));
        assert!(required_guest_png_names(true).any(|name| name == "css-wrapped-text-flow"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-integrated-text-flow"));
        assert!(required_guest_png_names(true).any(|name| name == "css-integrated-text-flow"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-dom-text-lines"));
        assert!(required_guest_png_names(true).any(|name| name == "css-dom-text-lines"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-sibling-block-flow"));
        assert!(required_guest_png_names(true).any(|name| name == "css-sibling-block-flow"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-retained-layout-cells"));
        assert!(required_guest_png_names(true).any(|name| name == "css-retained-layout-cells"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-cascade-paint"));
        assert!(required_guest_png_names(true).any(|name| name == "css-cascade-paint"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-box-model-paint"));
        assert!(required_guest_png_names(true).any(|name| name == "css-box-model-paint"));
        assert!(!required_guest_png_names(false).any(|name| name == "css-layout-primitives"));
        assert!(required_guest_png_names(true).any(|name| name == "css-layout-primitives"));
    }

    #[test]
    fn guest_png_capture_requires_unique_bounded_complete_record_before_exit() {
        // Parser unit test only: sentinel PNG signature and IEND; actual
        // image correctness is independently decoded in the guest.
        let record =
            "r9 guest-png bitmap-rgba 89504e470d0a1a0a0000000049454e44ae426082".to_string();
        let exit = "stdgfx: exited".to_string();
        let image = guest_png_capture(&[record.clone(), exit.clone()], "bitmap-rgba").unwrap();
        assert!(image.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(guest_png_capture(&[exit.clone(), record.clone()], "bitmap-rgba").is_err());
        assert!(
            guest_png_capture(&[record.clone(), record.clone(), exit.clone()], "bitmap-rgba")
                .is_err()
        );
        assert!(guest_png_capture(&[record.clone(), exit.clone()], "bitmap-bgra").is_err());
        assert!(
            guest_png_capture(&["r9 guest-png bitmap-rgba 0g".into(), exit.clone()], "bitmap-rgba")
                .is_err()
        );
        assert!(
            guest_png_capture(
                &[format!("r9 guest-png bitmap-rgba {}", "00".repeat(4097)), exit.clone()],
                "bitmap-rgba"
            )
            .is_err()
        );
        assert!(
            guest_png_capture(
                &["r9 guest-png bitmap-rgba 89504e470d0a1a0a".into(), exit],
                "bitmap-rgba"
            )
            .is_err()
        );
    }

    #[test]
    fn reftest_requires_all_four_independent_matching_captures() {
        let a = "89504e470d0a1a0a0000000049454e44ae426082";
        let b = "89504e470d0a1a0a0100000049454e44ae426082";
        for profile in ["color", "hwb", "oklch"] {
            let mut lines = vec![
                format!("% stdgfx {profile}-input"),
                format!("r9 guest-png css-fetched-{profile}-input-document {a}"),
                format!("r9 guest-png css-fetched-{profile}-input-compositor {a}"),
                format!(
                    "r9 upstream {profile} input: original fetched HTML, native layout and replay ok"
                ),
                format!("% stdgfx {profile}-ref"),
                format!("r9 guest-png css-fetched-{profile}-ref-document {a}"),
                format!("r9 guest-png css-fetched-{profile}-ref-compositor {a}"),
                format!(
                    "r9 upstream {profile} reference: original fetched HTML, native layout and replay ok"
                ),
            ];
            assert!(verify_color_reftest_captures(&lines, profile).is_ok());
            let previous = lines[6].clone();
            lines[6] = format!("r9 guest-png css-fetched-{profile}-ref-compositor {b}");
            assert!(verify_color_reftest_captures(&lines, profile).is_err());
            lines[6] = previous;
            lines.remove(5);
            assert!(verify_color_reftest_captures(&lines, profile).is_err());
        }
    }

    #[test]
    fn fetched_png_requires_the_shell_command_and_success() {
        for name in [
            "css-fetched-document",
            "css-fetched-compositor",
            "css-fetched-multi-document",
            "css-fetched-multi-compositor",
            "css-fetched-color-input-document",
            "css-fetched-color-input-compositor",
            "css-fetched-color-ref-document",
            "css-fetched-color-ref-compositor",
            "css-fetched-hwb-input-document",
            "css-fetched-hwb-input-compositor",
            "css-fetched-hwb-ref-document",
            "css-fetched-hwb-ref-compositor",
            "css-fetched-oklch-input-document",
            "css-fetched-oklch-input-compositor",
            "css-fetched-oklch-ref-document",
            "css-fetched-oklch-ref-compositor",
            "css-fetched-ua-document",
            "css-fetched-ua-compositor",
            "css-fetched-fixed-document",
            "css-fetched-fixed-compositor",
            "css-fetched-boxes-document",
            "css-fetched-boxes-compositor",
            "css-fetched-borders-document",
            "css-fetched-borders-compositor",
            "css-fetched-margins-document",
            "css-fetched-margins-compositor",
            "css-fetched-sizing-document",
            "css-fetched-sizing-compositor",
            "css-fetched-minmax-document",
            "css-fetched-minmax-compositor",
            "css-fetched-auto-margins-document",
            "css-fetched-auto-margins-compositor",
            "css-fetched-aligned-document",
            "css-fetched-aligned-compositor",
        ] {
            let (start, end, wrong) = if name.starts_with("css-fetched-color-input-") {
                (
                    "% stdgfx color-input",
                    "r9 upstream color input: original fetched HTML, native layout and replay ok",
                    "% stdgfx color-ref",
                )
            } else if name.starts_with("css-fetched-color-ref-") {
                (
                    "% stdgfx color-ref",
                    "r9 upstream color reference: original fetched HTML, native layout and replay ok",
                    "% stdgfx color-input",
                )
            } else if name.starts_with("css-fetched-hwb-input-") {
                (
                    "% stdgfx hwb-input",
                    "r9 upstream hwb input: original fetched HTML, native layout and replay ok",
                    "% stdgfx hwb-ref",
                )
            } else if name.starts_with("css-fetched-hwb-ref-") {
                (
                    "% stdgfx hwb-ref",
                    "r9 upstream hwb reference: original fetched HTML, native layout and replay ok",
                    "% stdgfx hwb-input",
                )
            } else if name.starts_with("css-fetched-oklch-input-") {
                (
                    "% stdgfx oklch-input",
                    "r9 upstream oklch input: original fetched HTML, native layout and replay ok",
                    "% stdgfx oklch-ref",
                )
            } else if name.starts_with("css-fetched-oklch-ref-") {
                (
                    "% stdgfx oklch-ref",
                    "r9 upstream oklch reference: original fetched HTML, native layout and replay ok",
                    "% stdgfx oklch-input",
                )
            } else if name.starts_with("css-fetched-ua-") {
                (
                    "% stdgfx fetched-ua",
                    "r9 fetched UA document: pinned default CSS, author override and native layout ok",
                    "% stdgfx fetched-boxes",
                )
            } else if name.starts_with("css-fetched-fixed-") {
                (
                    "% stdgfx fetched-fixed",
                    "r9 fetched fixed document: mounted tab HTML, definite text height and replay ok",
                    "% stdgfx fetched-boxes",
                )
            } else if name.starts_with("css-fetched-aligned-") {
                (
                    "% stdgfx fetched-aligned",
                    "r9 fetched aligned document: mounted tab HTML, native wrapped line alignment and replay ok",
                    "% stdgfx fetched-auto-margins",
                )
            } else if name.starts_with("css-fetched-auto-margins-") {
                (
                    "% stdgfx fetched-auto-margins",
                    "r9 fetched auto margins document: mounted tab HTML, native horizontal auto margins and replay ok",
                    "% stdgfx fetched-minmax",
                )
            } else if name.starts_with("css-fetched-minmax-") {
                (
                    "% stdgfx fetched-minmax",
                    "r9 fetched minmax document: mounted tab HTML, native definite constraints and replay ok",
                    "% stdgfx fetched-sizing",
                )
            } else if name.starts_with("css-fetched-sizing-") {
                (
                    "% stdgfx fetched-sizing",
                    "r9 fetched sizing document: mounted tab HTML, native border box percentages and replay ok",
                    "% stdgfx fetched-margins",
                )
            } else if name.starts_with("css-fetched-margins-") {
                (
                    "% stdgfx fetched-margins",
                    "r9 fetched margins document: mounted tab HTML, native signed sibling collapse and replay ok",
                    "% stdgfx fetched-borders",
                )
            } else if name.starts_with("css-fetched-borders-") {
                (
                    "% stdgfx fetched-borders",
                    "r9 fetched borders document: mounted tab HTML, native solid border geometry and replay ok",
                    "% stdgfx fetched-boxes",
                )
            } else if name.starts_with("css-fetched-boxes-") {
                (
                    "% stdgfx fetched-boxes",
                    "r9 fetched boxes document: mounted tab HTML, native variable viewport and replay ok",
                    "% stdgfx fetched-multi",
                )
            } else if name.starts_with("css-fetched-multi-") {
                (
                    "% stdgfx fetched-multi",
                    "r9 fetched multi-font document: mounted tab HTML, native layout and replay ok",
                    "% stdgfx fetched",
                )
            } else {
                (
                    "% stdgfx fetched",
                    "r9 fetched document: mounted tab HTML, native layout and replay ok",
                    "% stdgfx fetched-multi",
                )
            };
            let record = format!("r9 guest-png {name} 89504e470d0a1a0a0000000049454e44ae426082");
            let capture = |lines: &[&str]| {
                guest_png_capture(
                    &lines.iter().map(|line| (*line).to_string()).collect::<Vec<_>>(),
                    name,
                )
            };
            assert!(capture(&["stdgfx: exited", start, &record, end]).is_ok());
            assert!(capture(&[&record, start, end]).is_err());
            assert!(capture(&[start, end, &record]).is_err());
            assert!(capture(&[start, &record]).is_err());
            assert!(capture(&[start, &record, end, &record]).is_err());
            assert!(capture(&[wrong, &record, end]).is_err());
        }
    }

    #[test]
    fn dual_std_smoke_runs_both_lanes_in_order_and_stops_on_failure() {
        let mut lanes = Vec::new();
        run_smoke_lanes(true, false, |seeded, shard| {
            lanes.push((seeded, shard));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            lanes,
            [
                (false, FetchedShard::Full),
                (true, FetchedShard::PagesAndColors),
                (true, FetchedShard::Layout)
            ]
        );
        lanes.clear();
        run_smoke_lanes(false, true, |seeded, shard| {
            lanes.push((seeded, shard));
            Ok(())
        })
        .unwrap();
        assert_eq!(lanes, [(true, FetchedShard::Full)]);
        lanes.clear();
        assert!(
            run_smoke_lanes(true, false, |seeded, shard| {
                lanes.push((seeded, shard));
                Err("unseeded lane failed".into())
            })
            .is_err()
        );
        assert_eq!(lanes, [(false, FetchedShard::Full)]);
        assert!(run_smoke_lanes(true, true, |_, _| panic!("conflicting modes ran")).is_err());
    }

    #[test]
    fn seeded_shards_partition_all_original_fetched_commands_outputs_and_pngs() {
        let commands = fetched_commands();
        let first = FetchedShard::PagesAndColors;
        let last = FetchedShard::Layout;
        let split = b"echo http://fixture.r9.test/render-boxes > /proc/tabs/1/url\r".as_slice();
        let status = b"cat /env/status\r".as_slice();
        let a = first.select(&commands, split, status).unwrap();
        let b = last.select(&commands, split, status).unwrap();
        assert_eq!([a, b].concat(), commands);
        assert_eq!(a.iter().filter(|c| c.starts_with(b"stdgfx ")).count(), 10);
        assert_eq!(b.iter().filter(|c| c.starts_with(b"stdgfx ")).count(), 7);
        for seeded in [false, true] {
            let expected = fetched_output(seeded);
            let split = "% echo http://fixture.r9.test/render-boxes > /proc/tabs/1/url";
            let status = "% cat /env/status";
            let a = first.select(&expected, split, status).unwrap();
            let b = last.select(&expected, split, status).unwrap();
            assert_eq!([a, b].concat(), expected);
        }
        let a: std::collections::BTreeSet<_> = first.captures(true).collect();
        let b: std::collections::BTreeSet<_> = last.captures(true).collect();
        assert_eq!(
            a.union(&b).copied().collect::<std::collections::BTreeSet<_>>(),
            required_guest_png_names(true).collect()
        );
        assert_eq!(
            a.intersection(&b).copied().collect::<std::collections::BTreeSet<_>>(),
            required_guest_png_names(true).filter(|n| !fetched_capture_name(n)).collect()
        );
        assert_eq!(a.iter().filter(|n| fetched_capture_name(n)).count(), 20);
        assert_eq!(b.iter().filter(|n| fetched_capture_name(n)).count(), 14);
        assert_eq!(a.union(&b).count(), 55);
    }

    #[test]
    fn smoke_deadline_is_bounded_by_suite() {
        assert_eq!(smoke_timeout(false), Duration::from_secs(60));
        assert_eq!(smoke_timeout(true), Duration::from_secs(120));
    }

    #[test]
    fn prompts_are_counted_after_output_without_a_newline() {
        // The session up to the second `cat /bin/time`: each command's
        // prompt at the start of its line.
        let lines: Vec<String> = [
            "% factor 21",
            "21",
            "     3",
            "     7",
            "",
            "% cat",
            "typed at the console",
            "typed at the console",
            "% nosuch",
            "nosuch: '/bin/nosuch' file does not exist",
            "% echo typed at the shell",
            "typed at the shell",
            "% cat /bin/time",
            "cat: can't open /bin/time: '/bin/time' file does not exist",
            "% bind /dev /bin",
            "% cat /bin/time",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        // Seven prompts printed, seven inputs sent: nothing to type yet.
        assert_eq!(count_prompts(&lines, b""), 7);
        // The second cat prints the time, which has no trailing newline,
        // and the shell prints its prompt on the same line.  That prompt
        // is the eighth, and a start-of-line count misses it, so the test
        // would never send `unmount /bin` and both sides would wait out
        // the timeout.
        let time =
            format!("{:>11} {:>21} {:>21} {:>21} ", 4, 4823174752u64, 301448422u64, 62500000u64);
        assert_eq!(time.len(), 78);
        let mut partial = time.as_bytes().to_vec();
        partial.extend_from_slice(b"% ");
        assert_eq!(count_prompts(&lines, &partial), 8);
        // Once the unmount is typed and echoed, its line carries the
        // prompt, and the next prompt is a bare one in the partial.
        let mut lines = lines;
        lines.push(format!("{time}% unmount /bin"));
        assert_eq!(count_prompts(&lines, b"% "), 9);
    }
}
