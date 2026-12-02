use std::error::Error;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpStream;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let address = args.next().unwrap_or_else(|| "127.0.0.1".to_string());
    let port = args
        .next()
        .map(|value| value.parse::<u16>())
        .transpose()?
        .unwrap_or(6379);

    if args.next().is_some() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "uso: ferrum-client [host] [puerto]",
        )
        .into());
    }

    let stream = TcpStream::connect((address.as_str(), port))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut command = String::new();
    let mut response = String::new();

    println!("Conectado a FerrumKV en {address}:{port}. Escribe HELP para ver los comandos.");

    loop {
        print!("FerrumKV> ");
        stdout.flush()?;

        command.clear();
        if stdin.read_line(&mut command)? == 0 {
            break;
        }
        let command_line = command.trim_end_matches(&['\r', '\n'][..]);

        if command_line.eq_ignore_ascii_case("clear") || command_line.eq_ignore_ascii_case("cls") {
            print!("\x1b[2J\x1b[H");
            stdout.flush()?;
            continue;
        }

        if command_line.trim().is_empty() {
            continue;
        }

        writer.write_all(command_line.as_bytes())?;
        writer.write_all(b"\r\n")?;
        writer.flush()?;

        let command_name = command_line.trim();
        let is_help = command_name.eq_ignore_ascii_case("HELP");
        let is_keys = command_name.eq_ignore_ascii_case("KEYS");

        if is_help || is_keys {
            loop {
                response.clear();
                if reader.read_line(&mut response)? == 0 {
                    println!("El servidor cerró la conexión.");
                    return Ok(());
                }

                let response_line = response.trim_end_matches(&['\r', '\n'][..]);
                if response_line == "+END" {
                    break;
                }
                println!("{response_line}");
            }
            if is_help {
                println!("  CLEAR / CLS          Limpia esta terminal (comando local del cliente)");
            }
            continue;
        }

        response.clear();
        if reader.read_line(&mut response)? == 0 {
            println!("El servidor cerró la conexión.");
            break;
        }
        print!("{}", response);
        stdout.flush()?;

        if command_line.trim().eq_ignore_ascii_case("QUIT") {
            break;
        }
    }

    Ok(())
}
