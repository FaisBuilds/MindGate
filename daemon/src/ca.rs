use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_CA_PATH: &str = "/etc/mindgate/root-ca.pem";
pub const DEFAULT_CA_KEY_PATH: &str = "/etc/mindgate/root-ca.key";

pub fn ca_path() -> PathBuf {
    std::env::var_os("MINDGATE_ROOT_CA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CA_PATH))
}

pub fn ca_key_path() -> PathBuf {
    std::env::var_os("MINDGATE_ROOT_KEY")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DEFAULT_CA_KEY_PATH))
}

fn unique_temp_dir(prefix: &str) -> Result<PathBuf> {
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .context("system clock is before Unix epoch")?
        .as_nanos();

    let dir = std::env::temp_dir().join(format!("{prefix}-{unique}"));
    fs::create_dir_all(&dir).with_context(|| format!("failed to create temp dir {}", dir.display()))?;
    Ok(dir)
}

pub fn generate_root_ca() -> Result<(String, String)> {
    let openssl = std::env::var("OPENSSL_BIN").unwrap_or_else(|_| "openssl".to_string());
    let dir = unique_temp_dir("mindgate-ca")?;
    let key_path = dir.join("mindgate-root.key");
    let cert_path = dir.join("mindgate-root.pem");

    let status = Command::new(&openssl)
        .args([
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-keyout",
            key_path.to_str().context("key path is not valid UTF-8")?,
            "-out",
            cert_path.to_str().context("cert path is not valid UTF-8")?,
            "-days",
            "3650",
            "-nodes",
            "-subj",
            "/CN=MindGate Local Root CA/O=MindGate/C=US",
        ])
        .status()
        .with_context(|| format!("failed to execute {openssl}; install OpenSSL to generate the local MITM CA"))?;

    if !status.success() {
        bail!("openssl failed to generate a root CA certificate");
    }

    let cert_pem = fs::read_to_string(&cert_path)
        .with_context(|| format!("failed to read generated cert {}", cert_path.display()))?;
    let key_pem = fs::read_to_string(&key_path)
        .with_context(|| format!("failed to read generated key {}", key_path.display()))?;

    let cert_path_out = ca_path();
    let key_path_out = ca_key_path();
    if let Some(parent) = cert_path_out.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::write(&cert_path_out, &cert_pem)
        .with_context(|| format!("failed to write {}", cert_path_out.display()))?;
    fs::write(&key_path_out, &key_pem)
        .with_context(|| format!("failed to write {}", key_path_out.display()))?;

    let _ = fs::remove_file(&key_path);
    let _ = fs::remove_file(&cert_path);
    Ok((cert_pem, key_pem))
}

fn install_debian_like(cert_pem: &str) -> Result<()> {
    let cert_path = Path::new("/usr/local/share/ca-certificates/mindgate-root-ca.crt");
    if let Some(parent) = cert_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::write(cert_path, cert_pem)
        .with_context(|| format!("failed to write {}", cert_path.display()))?;

    let status = Command::new("update-ca-certificates")
        .status()
        .with_context(|| "update-ca-certificates not found; install ca-certificates")?;

    if !status.success() {
        bail!("update-ca-certificates failed while installing the MindGate root CA");
    }

    Ok(())
}

fn install_redhat_like(cert_pem: &str) -> Result<()> {
    let cert_path = Path::new("/etc/pki/ca-trust/source/anchors/mindgate-root-ca.pem");
    if let Some(parent) = cert_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    fs::write(cert_path, cert_pem)
        .with_context(|| format!("failed to write {}", cert_path.display()))?;

    let status = Command::new("update-ca-trust")
        .args(["extract"])
        .status()
        .with_context(|| "update-ca-trust not found; install ca-certificates on this distro")?;

    if !status.success() {
        bail!("update-ca-trust failed while installing the MindGate root CA");
    }

    Ok(())
}

pub fn install_system_trust_store(cert_pem: &str) -> Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        bail!("root is required to install the MindGate root CA in the system trust store");
    }

    if Command::new("update-ca-certificates").status().is_ok() {
        return install_debian_like(cert_pem);
    }

    if Command::new("update-ca-trust").status().is_ok() {
        return install_redhat_like(cert_pem);
    }

    bail!("no supported system trust-store updater found (update-ca-certificates or update-ca-trust)");
}

pub fn ensure_ca() -> Result<()> {
    let path = ca_path();
    if path.exists() {
        return Ok(());
    }

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }

    let (cert_pem, _) = generate_root_ca()?;
    fs::write(&path, &cert_pem)
        .with_context(|| format!("failed to write local CA to {}", path.display()))?;

    // Try to install the root cert into the system trust store on supported Linux
    // distributions. If the system updater is unavailable or the current process is
    // not running as root, we still keep the local CA bytes on disk for the next
    // install or manual trust-store step.
    if unsafe { libc::geteuid() } == 0 {
        if let Err(error) = install_system_trust_store(&cert_pem) {
            return Err(error).context("MITM CA generated locally but trust-store install failed");
        }
    }

    Ok(())
}

pub fn root_material() -> Result<(String, String)> {
    let cert_path = ca_path();
    let key_path = ca_key_path();

    if cert_path.exists() && key_path.exists() {
        let cert_pem = fs::read_to_string(&cert_path)
            .with_context(|| format!("failed to read {}", cert_path.display()))?;
        let key_pem = fs::read_to_string(&key_path)
            .with_context(|| format!("failed to read {}", key_path.display()))?;
        return Ok((cert_pem, key_pem));
    }

    generate_root_ca()
}

pub fn sign_leaf_certificate(host: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    let (root_cert_pem, root_key_pem) = root_material()?;
    let dir = unique_temp_dir("mindgate-leaf")?;
    let key_path = dir.join("leaf.key");
    let csr_path = dir.join("leaf.csr");
    let cert_path = dir.join("leaf.crt");
    let ext_path = dir.join("leaf.ext");

    let root_cert_path = dir.join("mindgate-root-ca.pem");
    let root_key_path = dir.join("mindgate-root-ca.key");
    fs::write(&root_cert_path, &root_cert_pem)
        .with_context(|| format!("failed to write {}", root_cert_path.display()))?;
    fs::write(&root_key_path, &root_key_pem)
        .with_context(|| format!("failed to write {}", root_key_path.display()))?;

    let host_name = host.split(':').next().unwrap_or(host);
    let ext = format!(
        "subjectAltName=DNS:{host_name}\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\n"
    );
    fs::write(&ext_path, ext)
        .with_context(|| format!("failed to write {}", ext_path.display()))?;

    let openssl = std::env::var("OPENSSL_BIN").unwrap_or_else(|_| "openssl".to_string());
    let req_status = Command::new(&openssl)
        .args([
            "req",
            "-new",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-keyout",
            key_path.to_str().context("leaf key path is not valid UTF-8")?,
            "-out",
            csr_path.to_str().context("leaf csr path is not valid UTF-8")?,
            "-subj",
            &format!("/CN={host_name}"),
        ])
        .status()
        .with_context(|| format!("failed to execute {openssl} for leaf certificate generation"))?;

    if !req_status.success() {
        bail!("openssl failed to generate the leaf CSR");
    }

    let x509_status = Command::new(&openssl)
        .args([
            "x509",
            "-req",
            "-in",
            csr_path.to_str().context("csr path is not valid UTF-8")?,
            "-CA",
            root_cert_path.to_str().context("root cert path is not valid UTF-8")?,
            "-CAkey",
            root_key_path.to_str().context("root key path is not valid UTF-8")?,
            "-CAcreateserial",
            "-out",
            cert_path.to_str().context("cert path is not valid UTF-8")?,
            "-days",
            "365",
            "-sha256",
            "-extfile",
            ext_path.to_str().context("ext path is not valid UTF-8")?,
        ])
        .status()
        .with_context(|| format!("failed to execute {openssl} for leaf signing"))?;

    if !x509_status.success() {
        bail!("openssl failed to sign the leaf certificate with the local root CA");
    }

    let cert_pem = fs::read(&cert_path)
        .with_context(|| format!("failed to read signed cert {}", cert_path.display()))?;
    let key_pem = fs::read(&key_path)
        .with_context(|| format!("failed to read signed key {}", key_path.display()))?;

    Ok((cert_pem, key_pem))
}

#[cfg(test)]
mod tests {
    use super::generate_root_ca;
    use std::env;

    #[test]
    fn generates_a_root_ca_pem_bundle() {
        let temp_dir = env::temp_dir().join(format!("mindgate-ca-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        let cert_path = temp_dir.join("root-ca.pem");
        let key_path = temp_dir.join("root-ca.key");

        let old_cert = env::var_os("MINDGATE_ROOT_CA");
        let old_key = env::var_os("MINDGATE_ROOT_KEY");
        env::set_var("MINDGATE_ROOT_CA", &cert_path);
        env::set_var("MINDGATE_ROOT_KEY", &key_path);

        let (root_cert, root_key) = generate_root_ca().unwrap();
        assert!(root_cert.contains("BEGIN CERTIFICATE"));
        assert!(root_key.contains("BEGIN") && root_key.contains("PRIVATE KEY"));
        assert!(cert_path.exists());
        assert!(key_path.exists());

        if let Some(value) = old_cert { env::set_var("MINDGATE_ROOT_CA", value); } else { env::remove_var("MINDGATE_ROOT_CA"); }
        if let Some(value) = old_key { env::set_var("MINDGATE_ROOT_KEY", value); } else { env::remove_var("MINDGATE_ROOT_KEY"); }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
