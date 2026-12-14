//! Certificates for the tests that need a TLS server: a CA, a server certificate and a client
//! certificate in every form the settings read, made with the `openssl` command.

use std::{fs, path::Path};

/// Runs `openssl` with `arguments` in `dir`.
pub(super) fn openssl(dir: &Path, arguments: &[&str]) {
    let status = std::process::Command::new("openssl")
        .args(arguments)
        .current_dir(dir)
        .stderr(std::process::Stdio::null())
        .status()
        .expect("openssl runs");
    assert!(status.success(), "openssl {arguments:?}");
}

/// A CA, a server certificate and a client certificate in every form `Ssl` reads.
pub(super) fn certificates(dir: &Path) {
    // Version 3 certificates: rustls does not take the version 1 ones `x509` makes alone.
    fs::write(dir.join("ext.cnf"), "basicConstraints=CA:FALSE\n").unwrap();
    let run = |arguments: &[&str]| openssl(dir, arguments);
    run(&[
        "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem",
        "-subj", "/CN=ca", "-days", "2",
    ]);
    for (name, subject) in [("server", "/CN=localhost"), ("client", "/CN=client")] {
        let (key, request, certificate) = (
            format!("{name}.key"),
            format!("{name}.csr"),
            format!("{name}.pem"),
        );
        run(&[
            "req", "-newkey", "rsa:2048", "-nodes", "-keyout", &key, "-out", &request, "-subj",
            subject,
        ]);
        run(&[
            "x509",
            "-req",
            "-in",
            &request,
            "-CA",
            "ca.pem",
            "-CAkey",
            "ca.key",
            "-CAcreateserial",
            "-extfile",
            "ext.cnf",
            "-out",
            &certificate,
            "-days",
            "2",
        ]);
    }
    run(&[
        "x509",
        "-in",
        "client.pem",
        "-outform",
        "DER",
        "-out",
        "client.der",
    ]);
    run(&[
        "pkey",
        "-in",
        "client.key",
        "-outform",
        "DER",
        "-out",
        "client-pkcs8.der",
    ]);
    run(&[
        "rsa",
        "-in",
        "client.key",
        "-outform",
        "DER",
        "-out",
        "client-pkcs1.der",
    ]);
    run(&[
        "rsa",
        "-in",
        "client.key",
        "-traditional",
        "-out",
        "client-rsa.key",
    ]);
    let export = [
        "pkcs12",
        "-export",
        "-in",
        "client.pem",
        "-inkey",
        "client.key",
    ];
    let modern = [
        &export[..],
        &["-out", "modern.p12", "-passout", "pass:secret"],
    ]
    .concat();
    run(&modern);
    let legacy = [
        &export[..],
        &["-legacy", "-out", "legacy.p12", "-passout", "pass:secret"],
    ]
    .concat();
    run(&legacy);
}
