//! Signs an update package of the full install. The PRIVATE key is a 32 byte seed in a file that is never in git.
//!   pulse-sign public <seed file>                              prints the public key as 64 hex digits (the build variable PULSE_UPDATE_PUBKEY)
//!   pulse-sign sign <seed file> <version> <payload> <out file> writes the 64 byte signature of the version and the payload
//!   pulse-sign seed <out file>                                 writes a new seed (from the system's random source) if the file is not there
use pulse_update::sign;
use std::io::Read;

fn seed_from(path: &str) -> Result<[u8; 32], String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read the seed file {path}: {e}"))?;
    bytes.as_slice().try_into().map_err(|_| format!("the seed file {path} must hold exactly 32 bytes, it holds {}", bytes.len()))
}

fn run(args: &[String]) -> Result<(), String> {
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["public", seed] => {
            println!("{}", sign::hex_of(&sign::public_key(&seed_from(seed)?)));
            Ok(())
        }
        ["sign", seed, version, payload, out] => {
            let bytes = std::fs::read(payload).map_err(|e| format!("cannot read {payload}: {e}"))?;
            std::fs::write(out, sign::sign(&seed_from(seed)?, version, &bytes)).map_err(|e| format!("cannot write {out}: {e}"))
        }
        ["seed", out] => {
            if std::path::Path::new(out).exists() {
                return Err(format!("{out} exists: not overwritten"));
            }
            let mut seed = [0u8; 32];
            std::fs::File::open("/dev/urandom")
                .and_then(|mut f| f.read_exact(&mut seed))
                .map_err(|e| format!("no random source (this tool makes seeds on macOS and Linux): {e}"))?;
            let mut open = std::fs::OpenOptions::new();
            open.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
            std::io::Write::write_all(&mut open.open(out).map_err(|e| format!("cannot make {out}: {e}"))?, &seed)
                .map_err(|e| format!("cannot write {out}: {e}"))
        }
        _ => Err("usage: pulse-sign public <seed> | sign <seed> <version> <payload> <out> | seed <out>".to_string()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("pulse-sign: {e}");
        std::process::exit(1);
    }
}
