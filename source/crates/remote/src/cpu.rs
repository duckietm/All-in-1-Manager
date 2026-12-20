//! Whether the server's processor offers what the hotel's builds need.
//!
//! Node.js only turns on WebAssembly SIMD with SSSE3 and SSE4.1, and the Octane CMS build needs it (Vite's import
//! analysis in SvelteKit): without them `npm run build` stops with "Wasm SIMD unsupported". The Octane client, the
//! AtomCMS theme, Java (the emulator), MariaDB and Traefik run without them. They are part of x86-64-v2, which every
//! real x86-64 processor of the last fifteen years has, and which more prebuilt tools require over time. It is missing
//! when a VPS shows its virtual CPU as a generic model ("Common KVM processor", qemu64, kvm64), which the host can
//! change (CPU type "host").

/// The /proc/cpuinfo flags of x86-64-v2, with the names the CPU manuals use.
const X86_64_V2: [(&str, &str); 7] = [
    ("pni", "SSE3"),
    ("ssse3", "SSSE3"),
    ("sse4_1", "SSE4.1"),
    ("sse4_2", "SSE4.2"),
    ("popcnt", "POPCNT"),
    ("cx16", "CMPXCHG16B"),
    ("lahf_lm", "LAHF/SAHF"),
];

/// What Node.js needs for WebAssembly SIMD, so for the Octane CMS build (a part of x86-64-v2).
const NODE_BUILD: [&str; 2] = ["SSSE3", "SSE4.1"];

/// Prints the machine (`uname -m`) and the flags of the first processor, one per line. Needs no root.
pub const SCRIPT: &str = "uname -m; grep -m1 '^flags' /proc/cpuinfo 2>/dev/null | cut -d: -f2";

/// The x86-64-v2 features a processor lacks. Empty for another architecture (arm64 ...) and when nothing was read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Processor {
    pub missing: Vec<String>,
}

impl Processor {
    /// From `uname -m` and the flags line of /proc/cpuinfo. Only a feature that was really seen missing counts.
    pub fn new(machine: &str, flags: &str) -> Self {
        if machine.trim() != "x86_64" || flags.trim().is_empty() {
            return Self::default();
        }
        let present: std::collections::HashSet<&str> = flags.split_whitespace().collect();
        let missing = X86_64_V2.iter().filter(|(flag, _)| !present.contains(flag)).map(|(_, name)| name.to_string()).collect();
        Self { missing }
    }

    /// From the output of [`SCRIPT`].
    pub fn from_output(output: &str) -> Self {
        let mut lines = output.lines();
        Self::new(lines.next().unwrap_or_default(), lines.next().unwrap_or_default())
    }

    /// x86-64-v2 or newer (or not x86-64 at all).
    pub fn is_fine(&self) -> bool {
        self.missing.is_empty()
    }

    /// Lacks what the Octane CMS build needs (SSSE3, SSE4.1).
    pub fn blocks_node_build(&self) -> bool {
        self.missing.iter().any(|m| NODE_BUILD.contains(&m.as_str()))
    }

    /// The warning for the login log, or None when nothing is missing.
    pub fn warning(&self) -> Option<String> {
        if self.is_fine() {
            return None;
        }
        let consequence = if self.blocks_node_build() {
            "Building Octane CMS will stop with \"Wasm SIMD unsupported\" (Node.js needs SSSE3 and SSE4.1 for WebAssembly \
             SIMD); the emulator, the Octane client, AtomCMS and the database run fine."
        } else {
            "The hotel runs on it, but more and more prebuilt tools require x86-64-v2."
        };
        Some(format!(
            "  WARNING: this processor is not x86-64-v2 (missing: {}). {consequence} On a VPS the virtual CPU is shown as \
             a generic model: ask the host to set its CPU type to \"host\" (or x86-64-v2 or newer).",
            self.missing.join(", ")
        ))
    }
}

/// For a build script (in the prelude's world: `fail`): stops before npm install when the processor lacks what Node.js
/// needs for WebAssembly SIMD, instead of failing minutes later in the build. Nothing happens on other architectures or
/// when /proc/cpuinfo has no flags.
pub const NODE_BUILD_CHECK: &str = r#"if [ "$(uname -m)" = x86_64 ]; then
  cpu_flags=" $(grep -m1 '^flags' /proc/cpuinfo 2>/dev/null | cut -d: -f2) "
  cpu_missing=""
  case "$cpu_flags" in *" ssse3 "*) ;; *) cpu_missing="SSSE3" ;; esac
  case "$cpu_flags" in *" sse4_1 "*) ;; *) cpu_missing="${cpu_missing:+$cpu_missing, }SSE4.1" ;; esac
  if [ -n "$(echo $cpu_flags)" ] && [ -n "$cpu_missing" ]; then
    fail "This processor lacks $cpu_missing: Node.js then has no WebAssembly SIMD, and npm run build stops with \"Wasm SIMD unsupported\". On a VPS the virtual CPU is shown as a generic model (\"Common KVM processor\", kvm64): ask the host to set its CPU type to \"host\" (or x86-64-v2 or newer), then run this step again."
  fi
fi"#;

#[cfg(test)]
mod tests {
    use super::*;

    // A generic KVM CPU ("Common KVM processor") and a real one, as /proc/cpuinfo lists them.
    const KVM64: &str = " fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat pse36 clflush mmx fxsr sse sse2 \
                         ht syscall nx lm constant_tsc nopl xtopology cpuid tsc_known_freq pni cx16 x2apic hypervisor \
                         lahf_lm cpuid_fault pti";
    const XEON: &str = " fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat pse36 clflush mmx fxsr sse sse2 \
                        ss ht syscall nx pdpe1gb rdtscp lm constant_tsc rep_good nopl xtopology cpuid pni pclmulqdq ssse3 \
                        fma cx16 pcid sse4_1 sse4_2 x2apic movbe popcnt aes xsave avx f16c rdrand hypervisor lahf_lm abm \
                        3dnowprefetch avx2";

    #[test]
    fn a_generic_kvm_cpu_cannot_build_octane_cms() {
        let cpu = Processor::new("x86_64", KVM64);
        assert_eq!(cpu.missing, ["SSSE3", "SSE4.1", "SSE4.2", "POPCNT"]);
        assert!(cpu.blocks_node_build());
        let warning = cpu.warning().unwrap();
        assert!(warning.contains("missing: SSSE3, SSE4.1, SSE4.2, POPCNT") && warning.contains("Wasm SIMD"), "{warning}");
    }

    #[test]
    fn only_the_rest_of_x86_64_v2_missing_is_a_milder_warning() {
        let cpu = Processor::new("x86_64", &KVM64.replace(" pni ", " pni ssse3 sse4_1 "));
        assert_eq!(cpu.missing, ["SSE4.2", "POPCNT"]);
        assert!(!cpu.blocks_node_build());
        assert!(!cpu.warning().unwrap().contains("Wasm SIMD"));
    }

    #[test]
    fn a_real_cpu_and_other_machines_are_fine() {
        assert!(Processor::new("x86_64", XEON).is_fine());
        assert!(Processor::new("x86_64", XEON).warning().is_none());
        // Not x86-64, or nothing read: no warning.
        assert!(Processor::new("aarch64", "fp asimd evtstrm").is_fine());
        assert!(Processor::new("x86_64", "").is_fine());
    }

    #[test]
    fn reads_the_script_output() {
        assert_eq!(Processor::from_output(&format!("x86_64\n{KVM64}\n")).missing.len(), 4);
        assert!(Processor::from_output(&format!("x86_64\n{XEON}\n")).is_fine());
        assert!(Processor::from_output("").is_fine());
    }

    /// The build check in bash, against fake /proc/cpuinfo flags (uname and grep replaced by functions).
    #[test]
    #[cfg_attr(windows, ignore = "the check runs on the Linux server; Windows' bash is the WSL launcher")]
    fn the_build_check_stops_only_without_ssse3_and_sse4_1() {
        let run = |machine: &str, flags: &str| {
            let script = format!(
                "fail() {{ echo \"FAIL: $1\"; exit 1; }}\nuname() {{ echo {machine}; }}\ngrep() {{ echo 'flags\t\t: {flags}'; }}\n{NODE_BUILD_CHECK}\necho OK"
            );
            let out = std::process::Command::new("bash").arg("-c").arg(script).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        assert!(run("x86_64", KVM64.trim()).starts_with("FAIL: This processor lacks SSSE3, SSE4.1:"));
        assert!(run("x86_64", &KVM64.trim().replace(" pni ", " pni ssse3 ")).starts_with("FAIL: This processor lacks SSE4.1:"));
        assert_eq!(run("x86_64", XEON.trim()), "OK");
        assert_eq!(run("aarch64", "fp asimd"), "OK");
        assert_eq!(run("x86_64", ""), "OK");
    }
}
