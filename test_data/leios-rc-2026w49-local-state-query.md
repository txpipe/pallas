# Leios rc-2026w49 local state query fixtures

The local state query reply of a node of the public Leios testnet and the view
cardano-cli printed of the same parameters, both read on 2026-12-12 at the
point of block 40696, slot 850719, hash
`9b89238527f36e4b894c17e098a8719c01d609b5b26fb8e6d2bed09e186e7195`, in epoch 39.

| | |
| --- | --- |
| node release | ouroboros-leios `rc-2026w49`, cardano-node 11.3.0.164 rev `2d43d1c5` |
| network | network magic 164 |
| capture | a local state query client on the node's socket acquired the tip and sent `GetCBOR` of `GetCurrentPParams` in era 7 with pallas-network `queries_v16::get_cbor`, then wrote the bytes inside the one tag 24 item of the reply. cardano-cli ran against the same node, and the tip it read before and after was the same. |

| file | what |
| --- | --- |
| leios-rc-2026w49-local-state-query/get-current-pparams.cbor | the result of `GetCurrentPParams` in era 7, 4098 bytes, sha256 `65b002d6f10dc36973ec01c6515dc5db42948eebe9e14b96c88d8f2f464959b3`, without the `MsgResult` and hard fork wrappers |
| leios-rc-2026w49-local-state-query/protocol-parameters.json | the output of `cardano-cli dijkstra query protocol-parameters --testnet-magic 164` 11.7.0.0, sha256 `beaba8502b35adc9431e7181f8c3ac2883aea33a5543818256096a33403093c2` |

To make them again, run both queries at any point of epoch 39 on a node of
this release and network. The parameters change only at an epoch boundary, so
each point of the epoch gives the same parameters.
