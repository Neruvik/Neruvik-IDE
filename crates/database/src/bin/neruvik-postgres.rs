fn main() -> std::io::Result<()> {
    neruvik_database::worker::serve(neruvik_database::Kind::Postgres)
}
