fn main() -> anyhow::Result<()> {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/sample_resume.md");
    rikugan_core::benchmarks::bench_local(&fixture)?;
    Ok(())
}
