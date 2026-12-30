pub fn short(value: &str) -> Option<&str> {
    if matches!(value.len(), 40 | 64)
        && value
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
    {
        Some(&value[..12])
    } else {
        None
    }
}
