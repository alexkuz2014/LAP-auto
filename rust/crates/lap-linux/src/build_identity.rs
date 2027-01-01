//! Exact package build identity, distinct from a cryptographic signature.
fn build_commit() -> Option<&'static str>{
    option_env!("GITHUB_SHA").filter(|sha|sha.len()==40 && sha.bytes().all(|b|b.is_ascii_hexdigit()))
}
pub(crate) fn matches(expected:&str)->bool{
    expected.len()==40 && expected.bytes().all(|b|b.is_ascii_hexdigit()) && build_commit().is_some_and(|actual|actual.eq_ignore_ascii_case(expected))
}
