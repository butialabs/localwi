//! Local SSL with no outside tool: one local CA, and per project an ECDSA P-256 certificate for
//! its address and aliases. Trusting the CA once makes every project's https:// open without a warning.

use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use p256::ecdsa::{DerSignature, SigningKey};
use p256::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncodePublicKey, LineEnding};
use rand_core::{OsRng, RngCore};
use x509_cert::builder::{Builder, CertificateBuilder, Profile};
use x509_cert::der::asn1::Ia5String;
use x509_cert::der::{DecodePem, EncodePem};
use x509_cert::ext::pkix::name::GeneralName;
use x509_cert::ext::pkix::{ExtendedKeyUsage, SubjectAltName};
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::spki::SubjectPublicKeyInfoOwned;
use x509_cert::time::Validity;
use x509_cert::Certificate;

use crate::settings::app_data_dir;

pub const CA_NAME: &str = "Localwi Local CA";

pub fn ssl_dir() -> PathBuf {
    app_data_dir().join("ssl")
}

/// On Windows the key is encrypted with DPAPI, readable only by this account on this computer.
pub fn ca_files() -> (PathBuf, PathBuf) {
    let d = ssl_dir();
    (d.join("localwi-ca.crt"), d.join(CA_KEY_FILE))
}

#[cfg(windows)]
const CA_KEY_FILE: &str = "localwi-ca.key.dpapi";
#[cfg(not(windows))]
const CA_KEY_FILE: &str = "localwi-ca.key";

#[cfg(windows)]
pub(crate) fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CRYPT_INTEGER_BLOB};
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // 0x1 = CRYPTPROTECT_UI_FORBIDDEN
        if CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0x1, &mut out) == 0 {
            return Err(crate::i18n::tr("Windows couldn't encrypt the CA key."));
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(v)
    }
}

#[cfg(windows)]
pub(crate) fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};
    unsafe {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        if CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), 0x1, &mut out) == 0 {
            return Err(crate::i18n::tr("Windows couldn't decrypt the CA key (made by another Windows account or computer?). Make a new CA."));
        }
        let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(v)
    }
}

#[cfg(not(windows))]
pub(crate) fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(data.to_vec())
}
#[cfg(not(windows))]
pub(crate) fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(data.to_vec())
}

fn write_ca_key(path: &Path, pem: &str) -> Result<(), String> {
    // macOS: no DPAPI; the file is readable by this user only.
    crate::platform::write_private(path, &protect(pem.as_bytes())?).map_err(|e| format!("{}: {e}", path.display()))
}

fn read_ca_key(path: &Path) -> Result<String, String> {
    let raw = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    String::from_utf8(unprotect(&raw)?).map_err(|e| e.to_string())
}

pub fn project_files(name: &str) -> (PathBuf, PathBuf) {
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
    // Own folder, so no project name can collide with the CA's files.
    let d = ssl_dir().join("projects");
    (d.join(format!("{safe}.crt")), d.join(format!("{safe}.key")))
}

fn serial() -> Result<SerialNumber, String> {
    let mut b = [0u8; 16];
    OsRng.fill_bytes(&mut b);
    b[0] = (b[0] & 0x7f) | 0x01; // positive and never zero
    SerialNumber::new(&b).map_err(|e| e.to_string())
}

fn spki(key: &SigningKey) -> Result<SubjectPublicKeyInfoOwned, String> {
    let der = key.verifying_key().to_public_key_der().map_err(|e| e.to_string())?;
    SubjectPublicKeyInfoOwned::try_from(der.as_bytes()).map_err(|e| e.to_string())
}

fn days(n: u64) -> Duration {
    Duration::from_secs(n * 86_400)
}

fn write_pair(crt: &Path, crt_pem: &str, key: &Path, key_pem: &str) -> Result<(), String> {
    if let Some(d) = crt.parent() {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    fs::write(crt, crt_pem).map_err(|e| format!("{}: {e}", crt.display()))?;
    crate::platform::write_private(key, key_pem.as_bytes()).map_err(|e| format!("{}: {e}", key.display()))?;
    Ok(())
}

/// 10 years; replaces any earlier CA.
pub fn create_ca() -> Result<(), String> {
    let key = SigningKey::random(&mut OsRng);
    let subject = Name::from_str(&format!("CN={CA_NAME},O=Localwi")).map_err(|e| e.to_string())?;
    let validity = Validity::from_now(days(3650)).map_err(|e| e.to_string())?;
    let builder = CertificateBuilder::new(Profile::Root, serial()?, validity, subject, spki(&key)?, &key).map_err(|e| e.to_string())?;
    let cert = builder.build::<DerSignature>().map_err(|e| e.to_string())?;
    let crt_pem = cert.to_pem(LineEnding::LF).map_err(|e| e.to_string())?;
    let key_pem = key.to_pkcs8_pem(LineEnding::LF).map_err(|e| e.to_string())?;
    let (c, k) = ca_files();
    if let Some(d) = c.parent() {
        fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    fs::write(&c, crt_pem).map_err(|e| format!("{}: {e}", c.display()))?;
    write_ca_key(&k, &key_pem)?;
    Ok(())
}

/// Made first if missing.
fn load_ca() -> Result<(Certificate, SigningKey), String> {
    let (c, k) = ca_files();
    if !c.is_file() || !k.is_file() {
        create_ca()?;
    }
    let key_pem = match read_ca_key(&k) {
        Ok(p) => p,
        Err(_) => {
            // The key is bound to one account on one PC, so a folder from elsewhere can't read it: start
            // a new CA; certificates are remade and the new CA needs trusting again.
            let _ = fs::remove_file(&c);
            let _ = fs::remove_file(&k);
            create_ca()?;
            read_ca_key(&k)?
        }
    };
    let cert = Certificate::from_pem(fs::read(&c).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let key = SigningKey::from_pkcs8_pem(&key_pem).map_err(|e| e.to_string())?;
    Ok((cert, key))
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Hex; empty when there is no CA.
pub fn ca_serial() -> String {
    let (c, _) = ca_files();
    fs::read(&c).ok().and_then(|b| Certificate::from_pem(b).ok()).map(|c| hex(c.tbs_certificate.serial_number.as_bytes())).unwrap_or_default()
}

/// 825 days, the longest browsers accept. `names` like myapp.test; "localhost" is always added.
pub fn issue(names: &[String], crt: &Path, key_path: &Path) -> Result<(), String> {
    let (ca, ca_key) = load_ca()?;
    let mut hosts: Vec<String> = Vec::new();
    for n in names.iter().map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()) {
        if !hosts.contains(&n) {
            hosts.push(n);
        }
    }
    if hosts.is_empty() {
        return Err(crate::i18n::tr("The project has no address to make a certificate for."));
    }
    if !hosts.iter().any(|h| h == "localhost") {
        hosts.push("localhost".into());
    }
    let key = SigningKey::random(&mut OsRng);
    let subject = Name::from_str(&format!("CN={},O=Localwi", hosts[0])).map_err(|e| e.to_string())?;
    let validity = Validity::from_now(days(825)).map_err(|e| e.to_string())?;
    let profile = Profile::Leaf { issuer: ca.tbs_certificate.subject.clone(), enable_key_agreement: false, enable_key_encipherment: false };
    let mut builder = CertificateBuilder::new(profile, serial()?, validity, subject, spki(&key)?, &ca_key).map_err(|e| e.to_string())?;
    let mut san = Vec::new();
    for h in &hosts {
        san.push(GeneralName::DnsName(Ia5String::new(h).map_err(|e| e.to_string())?));
    }
    builder.add_extension(&SubjectAltName(san)).map_err(|e| e.to_string())?;
    builder.add_extension(&ExtendedKeyUsage(vec![x509_cert::der::oid::db::rfc5280::ID_KP_SERVER_AUTH])).map_err(|e| e.to_string())?;
    let cert = builder.build::<DerSignature>().map_err(|e| e.to_string())?;
    let crt_pem = cert.to_pem(LineEnding::LF).map_err(|e| e.to_string())?;
    let key_pem = key.to_pkcs8_pem(LineEnding::LF).map_err(|e| e.to_string())?;
    write_pair(crt, &crt_pem, key_path, &key_pem)?;
    // Record what it was made for, so a changed address or CA remakes it.
    let _ = fs::write(crt.with_extension("info"), stamp(&hosts));
    Ok(())
}

fn stamp(hosts: &[String]) -> String {
    format!("{}\n{}", ca_serial(), hosts.join(" "))
}

/// Remade when missing, made for other addresses, or signed by an older CA.
pub fn ensure_project(name: &str, names: &[String]) -> Result<(PathBuf, PathBuf), String> {
    let (crt, key) = project_files(name);
    let mut hosts: Vec<String> = names.iter().map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).collect();
    hosts.dedup();
    if !hosts.iter().any(|h| h == "localhost") {
        hosts.push("localhost".into());
    }
    let fresh = crt.is_file() && key.is_file() && fs::read_to_string(crt.with_extension("info")).is_ok_and(|s| s == stamp(&hosts)) && !ca_serial().is_empty();
    if !fresh {
        issue(&hosts, &crt, &key)?;
    }
    Ok((crt, key))
}

/// macOS: verify-cert accepts the CA (it's in a keychain with root trust settings).
#[cfg(not(windows))]
pub fn ca_trusted() -> bool {
    let (c, _) = ca_files();
    if ca_serial().is_empty() || !c.is_file() {
        return false;
    }
    std::process::Command::new("/usr/bin/security").args(["verify-cert", "-c"]).arg(&c).output().is_ok_and(|o| o.status.success())
}

/// macOS: add the CA to the login keychain as a trusted root. macOS asks for the password, so
/// call it off the UI thread.
#[cfg(not(windows))]
pub fn trust_ca() -> Result<(), String> {
    load_ca()?;
    let (c, _) = ca_files();
    let keychain = crate::platform::home().join("Library").join("Keychains").join("login.keychain-db");
    let out = std::process::Command::new("/usr/bin/security")
        .args(["add-trusted-cert", "-r", "trustRoot", "-k"])
        .arg(&keychain)
        .arg(&c)
        .output()
        .map_err(|e| format!("security: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let text = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if text.is_empty() { crate::i18n::tr("macOS didn't add it (cancelled?).") } else { text })
    }
}

/// For the current user.
#[cfg(windows)]
pub fn ca_trusted() -> bool {
    let serial = ca_serial();
    if serial.is_empty() {
        return false;
    }
    let mut cmd = crate::services::system_cmd("certutil");
    cmd.args(["-user", "-store", "Root", &serial]);
    crate::services::hide_window(&mut cmd);
    cmd.output().is_ok_and(|o| o.status.success())
}

/// Add the CA to the user's trusted roots. Windows asks for confirmation, so call it off the UI thread.
#[cfg(windows)]
pub fn trust_ca() -> Result<(), String> {
    load_ca()?;
    let (c, _) = ca_files();
    let mut cmd = crate::services::system_cmd("certutil");
    cmd.args(["-user", "-f", "-addstore", "Root"]).arg(&c);
    crate::services::hide_window(&mut cmd);
    let out = cmd.output().map_err(|e| format!("certutil: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if text.is_empty() { crate::i18n::tr("Windows didn't add it (cancelled?).") } else { text })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn makes_a_ca_and_a_project_certificate() {
        let dir = std::env::temp_dir().join(format!("localwi-cert-test-{}", std::process::id()));
        let (crt, key) = (dir.join("t.crt"), dir.join("t.key"));
        // A private CA in the temp folder, issued through the same steps.
        let ca_key = SigningKey::random(&mut OsRng);
        let subject = Name::from_str("CN=Test CA").unwrap();
        let b =
            CertificateBuilder::new(Profile::Root, serial().unwrap(), Validity::from_now(days(1)).unwrap(), subject, spki(&ca_key).unwrap(), &ca_key).unwrap();
        let ca = b.build::<DerSignature>().unwrap();
        let pem = ca.to_pem(LineEnding::LF).unwrap();
        assert!(pem.starts_with("-----BEGIN CERTIFICATE-----"));
        let back = Certificate::from_pem(pem.as_bytes()).unwrap();
        assert_eq!(back.tbs_certificate.subject, ca.tbs_certificate.subject);
        let kp = ca_key.to_pkcs8_pem(LineEnding::LF).unwrap();
        assert!(kp.starts_with("-----BEGIN PRIVATE KEY-----"));
        write_pair(&crt, &pem, &key, &kp).unwrap();
        assert!(crt.is_file() && key.is_file());
        // The encrypted CA key reads back the same.
        let enc = dir.join("ca.key.dpapi");
        write_ca_key(&enc, &kp).unwrap();
        #[cfg(windows)]
        assert!(!String::from_utf8_lossy(&fs::read(&enc).unwrap()).contains("PRIVATE KEY"));
        assert_eq!(read_ca_key(&enc).unwrap(), kp.to_string());
        let _ = fs::remove_dir_all(&dir);
    }

    /// In a scratch home: CA + project certificate, then certutil and `nginx -t` read them.
    /// Run with --ignored (it sets LOCALWI_HOME).
    #[test]
    #[ignore]
    fn nginx_and_windows_accept_it() {
        let tmp = std::env::temp_dir().join(format!("localwi-ssl-e2e-{}", std::process::id()));
        std::env::set_var("LOCALWI_HOME", &tmp);
        let (crt, key) = ensure_project("demo", &["demo.test".into(), "www.demo.test".into()]).unwrap();
        // Same addresses: kept.
        let before = fs::read_to_string(&crt).unwrap();
        ensure_project("demo", &["demo.test".into(), "www.demo.test".into()]).unwrap();
        assert_eq!(before, fs::read_to_string(&crt).unwrap());
        // Another address: remade.
        ensure_project("demo", &["demo.test".into()]).unwrap();
        assert_ne!(before, fs::read_to_string(&crt).unwrap());
        let (ca, _) = ca_files();
        let out = crate::services::system_cmd("certutil").arg("-verify").arg(&crt).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        println!("certutil:\n{text}");
        assert!(text.contains("demo.test"), "certutil couldn't read it");
        let dump = crate::services::system_cmd("certutil").arg("-dump").arg(&ca).output().unwrap();
        assert!(dump.status.success());
        // Nginx loads the pair.
        let nginx = fs::read_dir(r"C:\localwi\bin\nginx").ok().and_then(|rd| rd.flatten().map(|e| e.path().join("nginx.exe")).find(|p| p.is_file()));
        if let Some(nginx) = nginx {
            let p = tmp.join("ng");
            fs::create_dir_all(p.join("conf")).unwrap();
            fs::create_dir_all(p.join("logs")).unwrap();
            fs::create_dir_all(p.join("temp")).unwrap();
            let f = |x: &Path| x.display().to_string().replace('\\', "/");
            fs::write(
                p.join("conf").join("nginx.conf"),
                format!(
                    "events {{}}\nhttp {{ server {{ listen 127.0.0.1:59443 ssl; server_name demo.test; ssl_certificate \"{}\"; ssl_certificate_key \"{}\"; }} }}\n",
                    f(&crt),
                    f(&key)
                ),
            )
            .unwrap();
            let o = Command::new(nginx).arg("-t").arg("-p").arg(&p).arg("-c").arg("conf/nginx.conf").output().unwrap();
            let msg = String::from_utf8_lossy(&o.stderr).to_string();
            println!("nginx -t:\n{msg}");
            assert!(o.status.success(), "{msg}");
        }
        let _ = fs::remove_dir_all(&tmp);
    }
}
