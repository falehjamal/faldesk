//! Versi baris perintah, untuk pengujian dan pemakaian tanpa jendela utama.
use anyhow::{Context, Result, bail};
use rf_app::core::stay_online;
use rf_app::control::{Control, Source, now_us};
use rf_app::host;
use rf_app::store::{IdFile, identity, pc_name, save_server_code, server_code};
use rf_app::trust::Trust;
use rf_app::viewer::{Pass, Target};
use rf_app::{bench, session};
use rf_net::emulate::Spec;
use rf_net::{Node, Options, Peer, ServerCode, pair};
use rf_proto::id;
use std::io::Write;
use std::sync::Mutex;
use std::time::Duration;

const HELP: &str = "FalDesk: remote desktop LAN dan internet

  faldesk-cli                     menu interaktif
  faldesk-cli host                izinkan PC ini dikendalikan
      --pin 123456               PIN tetap (bawaan: acak tiap dijalankan)
      --name NAMA                nama yang terlihat di LAN
      --monitor N                monitor yang dibagikan (0 = pertama; di Wayland dipilih di dialog izinnya)
      --view-only                viewer hanya bisa melihat
  faldesk-cli list                cari host di LAN
  faldesk-cli view [ID|NAMA|IP]   kendalikan host, misalnya: view 123 456 789
      --pin 123456
      --password TEKS            password permanen PC itu, pengganti PIN
      --save                     simpan login di sana, lain kali cukup --ask
      --ask                      tanpa PIN: minta izin orang di sana
  faldesk-cli server KODE         simpan kode server untuk mode internet
      (tanpa kode server, aplikasi hanya bekerja di LAN)
  faldesk-cli bench               uji di jaringan buruk buatan
      --loss 5 --delay 40 --kbps 1000 --cut 0 --secs 15
      --file 100                 sambil mengambil file 100 MB dari host
      --back                     arah sebaliknya: mengirimnya ke host
      --both                     kedua arah sekaligus
      --rush                     file didahulukan daripada layar
      --guests 2                 dua orang lain ikut menonton";

pub fn main() -> Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn,rf_app=info,rf_media=info,zbus=error".into());
    tracing_subscriber::fmt().with_env_filter(filter).with_target(false).with_ansi(false).without_time().with_writer(std::io::stderr).init();
    rf_media::init_process();
    now_us();
    let mut args = Args(std::env::args().skip(1).collect());
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
    let cmd = args.word().unwrap_or_default();
    match cmd.as_str() {
        "host" => rt.block_on(run_host(args)),
        "list" => rt.block_on(async {
            let peers = viewer_node(None).await?.discover(Duration::from_secs(3)).await;
            if peers.is_empty() { println!("{NOT_FOUND}"); }
            for p in peers { println!("{}  ({})", p.name, p.addr.id.fmt_short()); }
            Ok(())
        }),
        "view" => run_view(&rt, args),
        "server" => {
            let code: ServerCode = args.word().context("kode server belum diisi")?.parse()?;
            args.done()?;
            save_server_code(Some(&code))?;
            println!("Kode server tersimpan. Mode internet memakai {}.", code.host);
            Ok(())
        }
        "bench" => {
            let spec = Spec { loss_pct: args.num("--loss", 0.0)?, delay_ms: args.num("--delay", 0)?, kbps: args.num("--kbps", 0)? };
            let plan = bench::Plan { spec, secs: args.num("--secs", 15)?, cut_secs: args.num("--cut", 0)?, file_mb: args.num("--file", 0)?, back: args.flag("--back"), both: args.flag("--both"), rush: args.flag("--rush"), guests: args.num("--guests", 0)? };
            args.done()?;
            rt.block_on(bench::run(plan))
        }
        "" => {
            println!("1. Izinkan PC ini dikendalikan\n2. Kendalikan PC lain");
            match ask("Pilih [1/2]: ")?.as_str() {
                "1" => rt.block_on(run_host(args)),
                "2" => run_view(&rt, args),
                _ => bail!("pilihan tidak dikenal"),
            }
        }
        "help" | "--help" | "-h" => { println!("{HELP}"); Ok(()) }
        other => bail!("perintah '{other}' tidak dikenal\n\n{HELP}"),
    }
}

fn pick_server(args: &mut Args) -> Result<Option<ServerCode>> {
    match args.value("--server")? { Some(c) => Ok(Some(c.parse()?)), None => server_code() }
}

const NOT_FOUND: &str = "Tidak ada host di LAN. Pastikan FalDesk berjalan di PC tujuan dan diizinkan di Windows Firewall.";

async fn run_host(mut args: Args) -> Result<()> {
    let pin = match args.value("--pin")? { Some(p) => p, None => pair::random_pin()? };
    if pin.len() != 6 || !pin.bytes().all(|b| b.is_ascii_digit()) { bail!("PIN harus 6 angka"); }
    let name = args.value("--name")?.unwrap_or_else(pc_name);
    let source = Source::Screen(args.num("--monitor", 0)?);
    // Layar contoh, untuk memeriksa tampilan tanpa menampilkan layar asli.
    #[cfg(debug_assertions)]
    let source = if args.flag("--sample-screen") { Source::Synthetic(Duration::from_secs(5)) } else { source };
    let control = Control::new(pin.clone(), !args.flag("--view-only"), Trust::open()?, || {});
    control.set_password(rf_app::store::password());
    let server = pick_server(&mut args)?;
    args.done()?;
    #[cfg(target_os = "linux")]
    {
        rf_app::linux::remember_consent()?;
        if !rf_media::permit::screen() { println!("Izinkan FalDesk di dialog yang muncul di layar PC ini, supaya bisa dikendalikan."); rf_media::permit::ask_screen(); }
    }
    let (mut id, server_set) = (IdFile::open(server.as_ref())?, server.is_some());
    let node = Node::start(Options { secret: identity("host")?, host_name: Some(name.clone()), mdns: true, bind: None, server, web: None }).await?;
    node.announce(&name, id.id)?;
    println!("\n  Nama : {name}");
    if let Some(i) = id.id { println!("  ID   : {}", id::show(i)); }
    // Emulator Android melihat PC ini di 10.0.2.2, dan tidak bisa menemukannya lewat mDNS.
    #[cfg(debug_assertions)]
    if let Some(a) = node.endpoint.bound_sockets().iter().find(|a| a.is_ipv4()) { println!("  Untuk emulator: {}@10.0.2.2:{}", node.endpoint.id(), a.port()); }
    println!("  PIN  : {} {}\n\nPC ini bisa dikendalikan selama jendela ini terbuka. Ctrl+C untuk berhenti.\n", &pin[..3], &pin[3..]);
    // Hanya perubahan yang dicetak, bukan setiap percobaan ulang.
    let said = Mutex::new((id.id, None));
    let online = server_set;
    tokio::select! {
        r = host::serve(&node, source, control.clone()) => r,
        _ = stay_online(&node, &name, &mut id, &control, |r| {
            let mut s = said.lock().unwrap();
            let ok = r.is_ok();
            match r {
                Ok(i) => { if s.0 != Some(i) { println!("  ID   : {}\n", id::show(i)); s.0 = Some(i); } if s.1 != Some(true) { println!("Terhubung ke server internet."); } }
                Err(e) => if s.1 != Some(false) { println!("Server internet tidak terjangkau, LAN tetap jalan. ({e})"); },
            }
            s.1 = Some(ok);
        }), if online => Ok(()),
    }
}

async fn viewer_node(server: Option<ServerCode>) -> Result<Node> {
    Node::start(Options { secret: identity("viewer")?, host_name: None, mdns: true, bind: None, server, web: None }).await
}

fn run_view(rt: &tokio::runtime::Runtime, mut args: Args) -> Result<()> {
    let (pin, password, server) = (args.value("--pin")?, args.value("--password")?, pick_server(&mut args)?);
    let (ask_there, save) = (args.flag("--ask"), args.flag("--save"));
    let mut words = vec![];
    while let Some(w) = args.word() { words.push(w); }
    args.done()?;
    let mut want = words.join(" ");
    if want.is_empty() && pin.is_none() && !ask_there { want = ask("ID atau nama PC (kosong = cari di LAN): ")?; }
    let node = rt.block_on(viewer_node(server))?;
    let peer = if let Some(ip) = rf_net::knock::parse(&want) {
        println!("Mencari {ip}...");
        rt.block_on(node.find_at(ip))?
    } else if let Some(id) = id::parse(&want) {
        println!("Mencari {}...", id::show(id));
        rt.block_on(node.find(id))?
    } else {
        println!("Mencari host di LAN...");
        choose(rt.block_on(node.discover(Duration::from_secs(3))), Some(want).filter(|w| !w.is_empty()))?
    };
    let pass = match pin { _ if ask_there => Pass::Ask, _ if password.is_some() => Pass::Password { password: password.unwrap_or_default(), save }, Some(pin) => Pass::Pin { pin, save }, None => Pass::Pin { pin: ask(&format!("PIN untuk {}: ", peer.name))?, save } };
    println!("Menyambungkan ke {}...", peer.name);
    let r = rt.block_on(session::run(&node, Target { addr: peer.addr, pass, me: pc_name() }, peer.name, |_| {}, |_| {}));
    // Tanpa menunggu, pamitnya bisa tidak terkirim. PC tujuan lalu mengira jaringannya putus, dan monitornya tetap hitam.
    let _ = rt.block_on(async { tokio::time::timeout(Duration::from_millis(1500), node.endpoint.close()).await });
    r
}

fn choose(mut peers: Vec<Peer>, want: Option<String>) -> Result<Peer> {
    if let Some(w) = &want { peers.retain(|p| p.name.eq_ignore_ascii_case(w) || p.addr.id.fmt_short().to_string() == *w); }
    if peers.is_empty() { bail!("{NOT_FOUND}"); }
    if peers.len() == 1 { return Ok(peers.remove(0)); }
    for (i, p) in peers.iter().enumerate() { println!("{}. {}  ({})", i + 1, p.name, p.addr.id.fmt_short()); }
    let n: usize = ask("Pilih nomor: ")?.parse().context("bukan angka")?;
    if n == 0 || n > peers.len() { bail!("nomor di luar daftar"); }
    Ok(peers.remove(n - 1))
}

fn ask(q: &str) -> Result<String> {
    print!("{q}");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(s.trim().to_string())
}

struct Args(Vec<String>);

impl Args {
    fn word(&mut self) -> Option<String> { let i = self.0.iter().position(|a| !a.starts_with("--"))?; Some(self.0.remove(i)) }
    fn flag(&mut self, k: &str) -> bool { let i = self.0.iter().position(|a| a == k); if let Some(i) = i { self.0.remove(i); } i.is_some() }
    fn value(&mut self, k: &str) -> Result<Option<String>> {
        let Some(i) = self.0.iter().position(|a| a == k) else { return Ok(None) };
        self.0.remove(i);
        if i >= self.0.len() { bail!("{k} butuh nilai"); }
        Ok(Some(self.0.remove(i)))
    }
    fn num<T: std::str::FromStr>(&mut self, k: &str, default: T) -> Result<T> {
        match self.value(k)? { Some(v) => v.parse().ok().with_context(|| format!("nilai {k} tidak valid: {v}")), None => Ok(default) }
    }
    fn done(&self) -> Result<()> { if self.0.is_empty() { Ok(()) } else { bail!("argumen tidak dikenal: {}", self.0.join(" ")) } }
}
