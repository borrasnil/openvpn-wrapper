# VPN Wrapper

This application acts as a wrapper around Proton VPN openvpn files, dinamically downloading configurations and randomizing the VPN proxy + some other options.
The program has three connection modes:
- Fastest   :   Connects to the fastest proxy
- Country   :   Connects to the fastest proxy by country
- Secure    :   Connects to a random secure core proxy  (default)

## Program Steps
1. From a list of aveliable countries and configurations the program selects one of them.
2. Downloads the propper configuration from the official Proton VPN website (https://account.protonvpn.com/downloads)
3. Reads the credentials from a .auth file containing Openvpn user and password (https://account.protonvpn.com/account-password)
4. Connects to the VPN server 

## Installation
```bash
cargo install --path .
```

## Usage
```bash
vpn-wrapper auth <path>
vpn-wrapper connect <fastest | country | secure> --protocol (udp/tcp)
vpn-wrapper stop
vpn-wrapper status
```

