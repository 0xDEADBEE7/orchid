//! Builds the HTTP clients for provider and sign-in traffic. They trust the
//! built-in roots plus an optional CA bundle (e.g. a corporate TLS proxy's CA).
use super::{ClientError, ClientErrorKind};
use reqwest::blocking::{Client, ClientBuilder};
use reqwest::Certificate;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// The CA bundle's file name in a configuration root.
pub const CA_BUNDLE: &str = "ca-bundle.pem";

/// PEM certificates trusted in addition to the built-in roots.
#[derive(Debug, Clone)]
pub struct CaBundle {
    pub path: PathBuf,
    certificates: Vec<Certificate>,
}

impl CaBundle {
    /// Reads a bundle; it must hold at least one PEM certificate, and every
    /// certificate must be valid, so a bad bundle fails here and not later
    /// inside a call that hides the cause (e.g. a Codex token refresh).
    pub fn load(path: &Path) -> Result<Self, ClientError> {
        let pem = std::fs::read(path).map_err(|error| bundle_error(path, error))?;
        let certificates =
            Certificate::from_pem_bundle(&pem).map_err(|error| bundle_error(path, error))?;
        if certificates.is_empty() {
            return Err(bundle_error(path, "no PEM certificates found"));
        }
        // PEM decoding doesn't parse the certificates; building a client does.
        let mut check = reqwest::Client::builder();
        for certificate in &certificates {
            check = check.add_root_certificate(certificate.clone());
        }
        check.build().map_err(|error| bundle_error(path, error))?;
        Ok(Self {
            path: path.to_owned(),
            certificates,
        })
    }
}

/// Finds the CA bundle for a configuration root (see [`find_ca_bundle`]).
pub fn ca_bundle(root: &Path) -> Result<Option<CaBundle>, ClientError> {
    let (env, home) = bundle_env();
    find_ca_bundle(env.as_deref(), root, home.as_deref())
}

/// Every path a bundle for `root` may be loaded from, now or once
/// `ORCHID_CA_BUNDLE` changes. The file tools refuse to write them.
pub fn ca_bundle_paths(root: &Path) -> Vec<PathBuf> {
    let (env, home) = bundle_env();
    let env = env.filter(|path| !path.is_empty()).map(PathBuf::from);
    env.into_iter()
        .chain(discovered(root, home.as_deref()))
        .collect()
}

/// Loads the first bundle found: `ORCHID_CA_BUNDLE` (which must be an absolute
/// path to an existing file when set and non-empty), then
/// `<root>/ca-bundle.pem`, then `<home>/.config/orchid/ca-bundle.pem`.
/// Missing discovered files are skipped.
pub fn find_ca_bundle(
    env: Option<&OsStr>,
    root: &Path,
    home: Option<&Path>,
) -> Result<Option<CaBundle>, ClientError> {
    let env_error =
        |error: ClientError| ClientError::new(error.kind, format!("ORCHID_CA_BUNDLE: {error}"));
    if let Some(path) = env.filter(|path| !path.is_empty()).map(Path::new) {
        // Tools and hooks run elsewhere and inherit the variable, so a
        // relative path would point at a different file there.
        if path.is_relative() {
            let message = format!("{} must be an absolute path", path.display());
            return Err(env_error(ClientError::new(
                ClientErrorKind::Configuration,
                message,
            )));
        }
        return CaBundle::load(path).map(Some).map_err(env_error);
    }
    discovered(root, home)
        .into_iter()
        .find(|path| path.exists())
        .map(|path| CaBundle::load(&path))
        .transpose()
}

/// The discovered bundle locations: the root's, then the home configuration's
/// (once if they are the same file).
fn discovered(root: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let in_root = root.join(CA_BUNDLE);
    let in_home = home
        .map(|home| home.join(".config/orchid").join(CA_BUNDLE))
        .filter(|path| *path != in_root);
    [Some(in_root), in_home].into_iter().flatten().collect()
}

/// `ORCHID_CA_BUNDLE` and `HOME` from the environment.
fn bundle_env() -> (Option<std::ffi::OsString>, Option<PathBuf>) {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    (std::env::var_os("ORCHID_CA_BUNDLE"), home)
}

/// Builds a client from `builder`, adding the bundle's certificates to the
/// built-in roots. Used for every HTTP client, so none can panic on build.
pub fn client(ca_bundle: Option<&CaBundle>, builder: ClientBuilder) -> Result<Client, ClientError> {
    let mut builder = builder;
    for certificate in ca_bundle.iter().flat_map(|bundle| &bundle.certificates) {
        builder = builder.add_root_certificate(certificate.clone());
    }
    // Certificates are only parsed here, so a build failure may be the bundle's.
    builder.build().map_err(|error| match ca_bundle {
        Some(bundle) => bundle_error(&bundle.path, error),
        None => ClientError::new(ClientErrorKind::Transport, error.to_string()),
    })
}

/// A configuration error naming the bundle.
fn bundle_error(path: &Path, detail: impl std::fmt::Display) -> ClientError {
    let message = format!("CA bundle {}: {detail}", path.display());
    ClientError::new(ClientErrorKind::Configuration, message)
}
