//! Public checksum contract tests.
use std::{error::Error as _, fs};

#[test]
fn blake3_published_multichunk_vector() {
    // BLAKE3 team test_vectors.json: 102400 bytes repeating 0 through 250.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input");
    let input: Vec<u8> = (0..102_400)
        .map(|index| u8::try_from(index % 251).unwrap())
        .collect();
    fs::write(&path, input).unwrap();
    assert_eq!(
        vaelpack_checksum::hash("blake3", &path).unwrap(),
        "bc3e3d41a1146b069abffad3c0d44860cf664390afce4d9661f7902e7943e085"
    );
}

#[test]
fn known_vectors_and_binary_across_chunks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input");
    let binary: Vec<u8> = (0..300).flat_map(|_| 0u8..=255).collect();
    // The abc digests are standard published test vectors. Binary expectations
    // were independently generated with Python hashlib over 300 copies of 0..=255.
    for (algorithm, abc, binary_digest) in [
        (
            "sha1",
            "a9993e364706816aba3e25717850c26c9cd0d89d",
            "a95b7b1b4576c981b236d7dbfc57c0baeeaf04ec",
        ),
        (
            "sha256",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
            "f8b0585eb91f58c007a5634362c9f90d8543822c113f702523bc7b73408a9392",
        ),
        (
            "sha384",
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
            "d24db4585a9ad5e95e17a3e48efdd6276cb9722f1a274921a9ebc1ddbeded23c8b9ada4969d772d356a1d175412d7089",
        ),
        (
            "sha512",
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f",
            "88490cfde452f8f6bb51c47bbed794d28770b2c69f69f61d21bc6f56fed92ebe20b189f2132a4ae458e3d87acaa0523a663a47b0788663f21cba2d68167e18c1",
        ),
        (
            "sha3-256",
            "3a985da74fe225b2045c172d6bd390bd855f086e3e9d525b46bfe24511431532",
            "df5ad351b1f7fedf8b1cee834a5808ddd8df293d06fe51271dd02987677f9cf4",
        ),
        (
            "sha3-512",
            "b751850b1a57168a5693cd924b6b096e08f621827444f70d884f5d0240d2712e10e116e9192af3c91a7ec57647e3934057340b4cf408d5a56592f8274eec53f0",
            "f0cb393e6bd17d2b16c5e2e2856cdab9d0f0c7082ae9b80c18255dbaf5355dbc84732897e36a8b94178a8de7e2b86e9417f667e8527447d05150c15943569763",
        ),
        (
            "blake2b",
            "ba80a53f981c4d0d6a2797b69f12f6e94c212f14685ac4b74b12bb6fdbffa2d17d87c5392aab792dc252d5de4533cc9518d38aa8dbf1925ab92386edd4009923",
            "244376fb797ae6c6ca594ee67320859e22c79dba8c8b12ea7657bf8fb34ff7247d459b6acd82045f88310db13abdcdbefb8948d6209819afe568e694b11d0f21",
        ),
        (
            "blake2s",
            "508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982",
            "47bfca8fc87cfca4b7dd43f040e6809fddb741066593f90ef6eedb8471957e5a",
        ),
    ] {
        fs::write(&path, b"abc").unwrap();
        assert_eq!(
            vaelpack_checksum::hash(algorithm, &path).unwrap(),
            abc,
            "{algorithm}"
        );
        fs::write(&path, &binary).unwrap();
        assert_eq!(
            vaelpack_checksum::hash(algorithm, &path).unwrap(),
            binary_digest,
            "{algorithm}"
        );
    }
    fs::write(&path, b"abc").unwrap();
    assert_eq!(
        vaelpack_checksum::hash("blake3", &path).unwrap(),
        "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85"
    );
    fs::write(&path, &binary).unwrap();
    assert_eq!(
        vaelpack_checksum::hash("blake3", &path).unwrap(),
        blake3::hash(&binary).to_hex().to_string()
    );
}

#[test]
fn errors_preserve_cause_and_path() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing");
    let error = vaelpack_checksum::hash("sha256", &path).unwrap_err();
    assert!(
        matches!(&error, vaelpack_checksum::Error::Io { path: original, .. } if original == &path)
    );
    assert_eq!(
        error
            .source()
            .unwrap()
            .downcast_ref::<std::io::Error>()
            .unwrap()
            .kind(),
        std::io::ErrorKind::NotFound
    );
    assert!(matches!(
        vaelpack_checksum::hash("unknown", &path),
        Err(vaelpack_checksum::Error::Unsupported { .. })
    ));
    #[cfg(unix)]
    assert!(matches!(
        vaelpack_checksum::hash("sha256", dir.path()),
        Err(vaelpack_checksum::Error::Io { .. })
    ));
}

#[test]
fn sparse_file_is_hashed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sparse");
    fs::File::create(&path)
        .unwrap()
        .set_len(32 * 1024 * 1024)
        .unwrap();
    // SHA-256 of 32 MiB of zero bytes, independently generated with hashlib.
    assert_eq!(
        vaelpack_checksum::hash("sha256", &path).unwrap(),
        "83ee47245398adee79bd9c0a8bc57b821e92aba10f5f9ade8a5d1fae4d8c4302"
    );
}
