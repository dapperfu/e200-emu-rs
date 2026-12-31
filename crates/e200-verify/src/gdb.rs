//! A QEMU process driven through its GDB remote protocol stub. QEMU is a black box here: only its
//! command line and this public protocol are used.

use crate::Result;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read, Write as _};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

pub const QEMU: &str = "/opt/e200-toolchain/bin/qemu-system-e200";

/// The QEMU binary, from `E200_QEMU` or the usual place.
pub fn binary() -> Option<PathBuf> {
    let path = std::env::var_os("E200_QEMU").map_or_else(|| QEMU.into(), PathBuf::from);
    path.exists().then_some(path)
}

#[derive(Debug)]
pub struct Qemu {
    child: Child,
    dir: PathBuf,
    stream: UnixStream,
    input: Vec<u8>,
    /// GDB register numbers by name.
    numbers: BTreeMap<String, u32>,
}

impl Drop for Qemu {
    /// Ends the process that `start` created, and no other.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn hex(text: &str) -> Result<u64> {
    u64::from_str_radix(text, 16).map_err(|_| format!("unexpected reply `{text}`").into())
}

fn connect(dir: &std::path::Path, child: &mut Child) -> Result<UnixStream> {
    for _ in 0..200 {
        if let Ok(s) = UnixStream::connect(dir.join("gdb")) {
            s.set_read_timeout(Some(Duration::from_secs(5)))?;
            return Ok(s);
        }
        if let Some(status) = child.try_wait()? {
            return Err(format!("QEMU ended with {status}").into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err("QEMU did not open its debug socket".into())
}

impl Qemu {
    /// Starts a halted machine with a private socket.
    pub fn start(machine: &str, cpu: &str) -> Result<Qemu> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let binary = binary().ok_or("no QEMU binary")?;
        let dir = std::env::temp_dir().join(format!("e200-verify-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let socket = format!(
            "socket,id=gdb,path={}/gdb,server=on,wait=off",
            dir.display()
        );
        let child = Command::new(binary)
            .args(["-M", machine, "-cpu", cpu, "-S", "-display", "none"])
            .args(["-serial", "none", "-monitor", "none", "-nodefaults"])
            .args(["-chardev", &socket, "-gdb", "chardev:gdb"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(dir.join("messages"))?)
            .spawn();
        let mut child = child.inspect_err(|_| {
            let _ = std::fs::remove_dir_all(&dir);
        })?;
        let stream = connect(&dir, &mut child).inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&dir);
        })?;
        let mut q = Qemu {
            child,
            dir,
            stream,
            input: vec![],
            numbers: BTreeMap::new(),
        };
        q.command("qSupported:xmlRegisters=powerpc;qXfer:features:read+")?;
        q.read_register_numbers()?;
        Ok(q)
    }

    /// Sends one packet and returns the reply without its frame.
    pub fn command(&mut self, body: &str) -> Result<String> {
        let sum = body.bytes().fold(0u8, u8::wrapping_add);
        self.stream
            .write_all(format!("${body}#{sum:02x}").as_bytes())?;
        loop {
            let start = self.input.iter().position(|b| *b == b'$');
            let end = self.input.iter().position(|b| *b == b'#');
            if let (Some(a), Some(b)) = (start, end)
                && self.input.len() >= b + 3
                && a < b
            {
                let reply = String::from_utf8_lossy(&self.input[a + 1..b]).into_owned();
                self.input.drain(..b + 3);
                self.stream.write_all(b"+")?;
                return Ok(reply);
            }
            let mut chunk = [0; 4096];
            match self.stream.read(&mut chunk)? {
                0 => {
                    let log = std::fs::read_to_string(self.dir.join("messages"))?;
                    let first = log.lines().next().unwrap_or("no message");
                    return Err(format!("QEMU ended: {first}").into());
                }
                n => self.input.extend_from_slice(&chunk[..n]),
            }
        }
    }

    fn accepted(&mut self, body: &str) -> Result<()> {
        match self.command(body)?.as_str() {
            "OK" => Ok(()),
            other => Err(format!("`{body:.40}` was answered with `{other}`").into()),
        }
    }

    fn document(&mut self, name: &str) -> Result<String> {
        let mut text = String::new();
        loop {
            let at = text.len();
            let part = self.command(&format!("qXfer:features:read:{name}:{at:x},ffb"))?;
            let (kind, body) = part.split_at(part.len().min(1));
            text.push_str(body);
            match kind {
                "m" if !body.is_empty() => {}
                "l" => return Ok(text),
                _ => return Err(format!("no target description {name}").into()),
            }
        }
    }

    fn read_register_numbers(&mut self) -> Result<()> {
        let quoted = |text: &str, key: &str| {
            let (_, rest) = text.split_once(&format!("{key}=\""))?;
            rest.split('"').next().map(str::to_string)
        };
        let target = self.document("target.xml")?;
        let mut next = 0;
        for part in target.split("<xi:include").skip(1) {
            let Some(file) = quoted(part, " href") else {
                continue;
            };
            for reg in self.document(&file)?.split("<reg ").skip(1) {
                let tag = reg.split('>').next().unwrap_or("");
                if let Some(n) = quoted(tag, "regnum") {
                    next = n.parse()?;
                }
                if let Some(name) = quoted(tag, "name") {
                    self.numbers.entry(name).or_insert(next);
                }
                next += 1;
            }
        }
        Ok(())
    }

    pub fn has(&self, name: &str) -> bool {
        self.numbers.contains_key(name)
    }
    fn number(&self, name: &str) -> Result<u32> {
        let n = self.numbers.get(name).copied();
        n.ok_or_else(|| format!("QEMU has no register {name}").into())
    }
    pub fn read(&mut self, name: &str) -> Result<u64> {
        let n = self.number(name)?;
        hex(&self.command(&format!("p{n:x}"))?)
    }
    /// Writes a register of `digits` hexadecimal digits.
    pub fn write(&mut self, name: &str, value: u64, digits: usize) -> Result<()> {
        let n = self.number(name)?;
        self.accepted(&format!("P{n:x}={value:0digits$x}"))
    }

    /// r0 to r31, pc, msr, cr, lr, ctr and xer.
    pub fn read_core(&mut self) -> Result<[u32; 38]> {
        let text = self.command("g")?;
        let mut regs = [0; 38];
        for (i, r) in regs.iter_mut().enumerate() {
            *r = hex(text.get(8 * i..8 * i + 8).ok_or("short register reply")?)? as u32;
        }
        Ok(regs)
    }
    pub fn write_core(&mut self, regs: &[u32; 38]) -> Result<()> {
        let mut body = String::from("G");
        for r in regs {
            write!(body, "{r:08x}")?;
        }
        self.accepted(&body)
    }
    pub fn read_memory(&mut self, at: u32, len: u32) -> Result<Vec<u8>> {
        let text = self.command(&format!("m{at:x},{len:x}"))?;
        if text.len() != 2 * len as usize {
            return Err(format!("no memory at {at:#x}: `{text:.8}`").into());
        }
        (0..text.len())
            .step_by(2)
            .map(|i| Ok(hex(&text[i..i + 2])? as u8))
            .collect()
    }
    pub fn write_memory(&mut self, at: u32, bytes: &[u8]) -> Result<()> {
        let mut body = format!("M{at:x},{:x}:", bytes.len());
        for b in bytes {
            write!(body, "{b:02x}")?;
        }
        self.accepted(&body)
    }
    /// Executes one instruction.
    pub fn step(&mut self) -> Result<()> {
        let reply = self.command("s")?;
        match reply.as_bytes().first() {
            Some(b'T' | b'S') => Ok(()),
            _ => Err(format!("step was answered with `{reply}`").into()),
        }
    }
}
