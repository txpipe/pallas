# Leios rc-2026w49 wire fixtures

Mini protocol messages captured between a pallas-network2 client and a relay of
the public Leios testnet, each file the CBOR of one message exactly as it
crossed the wire, with no mux header.

| | |
| --- | --- |
| node release | ouroboros-leios `rc-2026w49`, cardano-node rev `2d43d1c5`, ouroboros-network `7732e7ec`, ouroboros-consensus `d6856cd1` |
| network | network magic 164 |
| relay | `leios3-rel-c-1.play.dev.cardano.org:3001` |
| capture | tcpdump of the client's connection, 2026-12-07 |

| file | protocol | sent | message |
| --- | --- | --- | --- |
| handshake-propose.cbor | 0 | client to relay as initiator | `[0, {11..16: [164, true, 0, false]}]`, which the relay accepted at version 16 before serving a leios-fetch endorser block on the same connection |
