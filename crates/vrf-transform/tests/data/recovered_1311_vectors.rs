// Recovered from a global 13.11 replay in the C# reference parser's test
// fixture at michel-giehl/ValorantReplayParser@3e46cfa (MIT). The plaintexts
// match export groups also observed in global 13.10 replays; see the upstream
// test's provenance. These vectors cover the 64/32/8-bit staging and tail.
// Tuple: bit count, seed, ciphertext hex, expected plaintext hex.
pub const RECOVERED_1311_VECTORS: &[(usize, u32, &str, &str)] = &[
    (9, 11, "3900", "0000"),
    (26, 254, "5577AA01", "90040200"),
    (47, 1971, "88D27F30551C", "100CA2613000"),
    (
        122,
        1788,
        "2200F009813A2C181C1BE4920C176E03",
        "10841100000048959101000000000000",
    ),
    (
        153,
        397,
        "0002310000D400329094422931C008001FC90C01",
        "0C80400600001080000000001480400600000000",
    ),
];
