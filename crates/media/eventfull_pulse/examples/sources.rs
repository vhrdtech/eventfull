//! Prints the sound server's name and its sources. It opens no stream and changes nothing.

use eventfull_pulse::{Address, Client, Cookie, Error};

#[expect(clippy::print_stdout, reason = "the example's output")]
fn main() -> Result<(), Error> {
    let environment = |name: &str| std::env::var_os(name);
    let Some(address) = Address::find(environment) else {
        println!("no local sound server");
        return Ok(());
    };
    let mut client = Client::connect(&address, &Cookie::find(environment), "eventfull sources example")?;
    let server = client.server()?;
    println!("{}, protocol {}, default source {:?}", server.title(), client.version(), server.default_source);
    for source in client.sources()? {
        let spec = source.spec;
        println!("\n#{} {} ({})", source.index, source.name, source.description);
        println!("  {} Hz, {} channels, sample format {}", spec.rate, spec.channels, spec.format);
        println!("  gain {:.1} dB, mute {}, monitor of {:?}", source.gain_db(), source.mute, source.monitor_of);
        let keys = [
            "alsa.card",
            "alsa.device",
            "api.alsa.pcm.stream",
            "device.class",
            "device.bus",
            "device.api",
        ];
        for key in keys {
            println!("  {key} = {:?}", source.properties.get(key));
        }
    }
    println!(
        "\nrecording now: {:?}",
        client.recorders()?.iter().map(|r| (r.program().to_owned(), r.source)).collect::<Vec<_>>()
    );
    Ok(())
}
