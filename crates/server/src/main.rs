use anyhow::{Context, Result, bail};
use rf_server::{Config, Server};

const HELP: &str = "faldesk-server: relay dan pencarian ID

  faldesk-server --public 203.0.113.7
      --public ALAMAT   IP publik atau domain server ini (wajib)
      --port 443        buka TCP dan UDP port ini, serta UDP port berikutnya
      --behind 127.0.0.1:3340
                        TCP dipegang nginx, yang meneruskan ke alamat ini;
                        contohnya di packaging/server/nginx.conf
      --admin 127.0.0.1:3341
                        halaman admin di alamat ini, TANPA kata sandi; hanya
                        untuk dibuka lewat nginx, yang memintanya
      --listen 0.0.0.0
      --data DIR        kunci server dan daftar ID (bawaan: ./faldesk-data)";

#[tokio::main]
async fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_ansi(false).init();
    let (mut public, mut port, mut behind, mut admin, mut listen, mut data) = (None, 443, None, None, "0.0.0.0".to_string(), "faldesk-data".to_string());
    let mut args = std::env::args().skip(1);
    while let Some(k) = args.next() {
        if matches!(k.as_str(), "help" | "--help" | "-h") { println!("{HELP}"); return Ok(()); }
        let v = args.next().with_context(|| format!("{k} butuh nilai\n\n{HELP}"))?;
        match k.as_str() {
            "--public" => public = Some(v),
            "--port" => port = v.parse().context("port tidak valid")?,
            "--behind" => behind = Some(v.parse().context("alamat --behind tidak valid")?),
            "--admin" => admin = Some(v.parse().context("alamat --admin tidak valid")?),
            "--listen" => listen = v,
            "--data" => data = v,
            _ => bail!("{k} tidak dikenal\n\n{HELP}"),
        }
    }
    let public = public.with_context(|| format!("--public wajib diisi\n\n{HELP}"))?;
    let server = Server::start(Config { listen: listen.parse().context("alamat --listen tidak valid")?, port, public, behind, admin, data: data.clone().into() }).await?;
    // Supaya mudah dilihat lagi saat server berjalan di latar belakang.
    std::fs::write(std::path::Path::new(&data).join("kode.txt"), format!("{}\n", server.code))?;
    println!("Server berjalan. Kode server untuk aplikasi:\n\n{}\n\nCadangkan folder {data}: tanpa isinya semua aplikasi harus diatur ulang.", server.code);
    tokio::signal::ctrl_c().await?;
    server.stop().await;
    Ok(())
}
