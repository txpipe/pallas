# Dijkstra block fixtures

The three node blocks this branch adds, `dijkstra-rc-2026w42-7.block`,
`dijkstra-rc-2026w42-11.block` and `dijkstra-rc-2026w45-23123.block`, decode
without its decoder changes too: they pin that real blocks still read, not the
new shapes. No node-produced block that needs those changes is known yet, so
the vectors in `dijkstra-generated.md` are the only evidence for the shapes
they cover.

Real blocks from the Musashi testnet, as lowercase hex of the block exactly as
the node stored it, wrapper and all, no trailing newline.

| | |
| --- | --- |
| network | Musashi, network magic 164 |
| node release | ouroboros-leios `prototype-2026w36` |
| ledger commit | `1587f21a7d1306dc590c2749a5c66232ef66aad0` |
| shelley genesis hash | `1944510a4fd91415444285231058f6f6ff0f6f3ff3d0356c76c00c5a77f29567` |
| chain start | 2026-09-07T00:00:00Z, slot length 1, epoch length 21600 |
| Conway to Dijkstra | last Conway block 4254 at slot 86373, first Dijkstra block 4255 at slot 86463 |

The blocks were read out of the immutable chunks of a relay's chain database
(`https://leios1-rel-a-1.play.dev.cardano.org/leios.full.tar.zst`) with
pallas-hardano's chunk reader. Each hash is blake2b-256 of the header CBOR and
was checked against the header hash in the node's own secondary index, together
with the block's CRC32 and the header's offset and size.

| file | chunk/index | slot | block | hash | bytes | tag | txs | why |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| conway5.block | 00079/39 | 86373 | 4254 | `802112126cc600a6afc5193a0150aafd9f6563bec28207df7e6c20cc62e95f8e` | 862 | 7 | 0 | the last block before the fork, a Conway body under a twelve element header body |
| dijkstra1.block | 00080/0 | 86463 | 4255 | `d0c2a26a0192baf397b75cd38137987d82036c269089362842888279f3e19daf` | 862 | 8 | 0 | the first Dijkstra block, no transactions |
| dijkstra2.block | 00080/22 | 86855 | 4277 | `adb23531ebb61891912e6a4bdabcbaaa053223d2de342eedbaa9b6af4fb526f3` | 1689 | 8 | 1 | the first certificate |
| dijkstra3.block | 00264/18 | 285530 | 14094 | `294b3df1e6758e6f17f2b5a09ed469c6ec37c2db4d274264c8ee5edabe31229a` | 1064 | 8 | 1 | a plain transfer, the smallest block with a transaction |
| dijkstra4.block | 00268/0 | 289441 | 14212 | `f8926da4333a3ce5fdb7b60a00d80eb23da0823c6962f06abfdee149b59dae41` | 1827 | 8 | 1 | the first auxiliary data |
| dijkstra5.block | 00277/8 | 299514 | 14534 | `7b7c9f48ac331106e9f9ef03856090bc6275f09fca5bb4c789068d04c54b079a` | 2269 | 8 | 3 | three transactions |
| dijkstra6.block | 00270/0 | 291625 | 14278 | `dec1d7087ff0191191fd3bac1559ae1b9c40b93ad33ec9cfba1f2e4722019a23` | 3483 | 8 | 4 | four transactions with five certificates between them |
| dijkstra7.block | 00288/0 | 311104 | 14936 | `920a4883bf663cd3640af8ee87292edd391ff9b99debef2ba556f2f8e9d5761d` | 1232 | 8 | 1 | a one transaction block from a later chunk |
| dijkstra8.block | 00344/8 | 371723 | 17403 | `33a48eee693522320891dd4d1da8ee33c288c854eb25337802dbc4c912571d07` | 962 | 8 | 0 | the first Leios certificate, with an announcement |
| dijkstra9.block | 00346/20 | 374306 | 17512 | `112495349409ccaa7a57e810aa59b014337612438a3e07cd5ce1bb3126dfbbea` | 925 | 8 | 0 | a Leios certificate without an announcement |
| dijkstra10.block | 00341/23 | 369030 | 17297 | `917c72dcd2d2222df5cc82fcebea55c4f9135e5f1491afd66d79d48d52e42f60` | 3373 | 8 | 7 | body key 3, map and array outputs, certificates, auxiliary data, a bare set |
| dijkstra11.block | 00327/33 | 354033 | 16808 | `e45c1dc810ddfb36ffb9647eaf08861b4611fb4e872a227c00337dddf2680b8c` | 1088 | 8 | 1 | the smallest map form output |
| dijkstra12.block | 00352/29 | 380643 | 17794 | `3e0e56a9af0cb26e0641747ca835874135d02d35a29820a5e4de6beb37c17914` | 5689 | 8 | 24 | the smallest indefinite length container |
| dijkstra13.block | 00278/24 | 301082 | 14594 | `cf522686b27e452b3e261904058c7e323f3723e2f5c629e5a7542579b59474b4` | 1274 | 8 | 1 | certificate tag 9, vote delegation |
| dijkstra14.block | 00574/21 | 620349 | 28687 | `9b481f4b4fa46de9a1bde085570b5fc9d90f161f99bde7f63bfe4ed20dbc37bf` | 1734 | 8 | 1 | a transaction body writing its certificate set as a bare array rather than under tag 258 |
| dijkstra15.block | 00344/11 | 371916 | 17406 | `0db84efa0259153a240cecacd0f9e52f942d40f96b132ebd0d5b3526e19b3a7b` | 964 | 8 | 0 | an announced endorser block size of 71103, which needs the five byte uint |

These hashes are the ones this chain's node gives, over the whole header CBOR.
`MultiEraHeader::hash()` hashes a Dijkstra header over the bytes of the body
followed by the bytes of the signature, as the node of the Musashi headers
below does, so for `dijkstra1.block` to `dijkstra15.block` it gives other
values.

The `tag` column is the block wrapper tag. A Dijkstra header arriving on its
own over chainsync carries envelope tag 7 rather than the wrapper tag 8, and
that number was observed on a node rather than read from any file here.

What each fixture's transactions carry. Every other key and shape the era
models is exercised by no fixture and is modelled from the CDDL alone.

| file | body keys | witness keys | outputs | certificate tags | set arms | indefinite | leios certificate | announcement |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| dijkstra2.block | 0, 1, 2, 4 | 0 | array | 3 | tagged | 0 | nil | nil |
| dijkstra3.block | 0, 1, 2 | 0 | array | none | tagged | 0 | nil | nil |
| dijkstra4.block | 0, 1, 2, 4, 7 | 0 | array | 3, 7 | tagged | 0 | nil | nil |
| dijkstra5.block | 0, 1, 2, 4, 7 | 0 | array | 3, 7 | tagged | 0 | nil | nil |
| dijkstra6.block | 0, 1, 2, 4, 7 | 0 | array | 2, 3, 7 | tagged | 0 | nil | nil |
| dijkstra7.block | 0, 1, 2, 4 | 0 | array | 2 | tagged | 0 | nil | nil |
| dijkstra8.block | none | none | none | none | none | 0 | present | present |
| dijkstra9.block | none | none | none | none | none | 0 | present | nil |
| dijkstra10.block | 0, 1, 2, 3, 4, 7 | 0 | map, array | 3, 7 | tagged, bare | 0 | nil | nil |
| dijkstra11.block | 0, 1, 2 | 0 | map | none | bare | 0 | nil | nil |
| dijkstra12.block | 0, 1, 2 | 0 | array | none | tagged | 1 | nil | nil |
| dijkstra13.block | 0, 1, 2, 4 | 0 | array | 7, 9 | tagged | 0 | nil | nil |
| dijkstra14.block | 0, 1, 2, 3, 4 | 0 | map | 3 | bare | 0 | nil | nil |
| dijkstra15.block | none | none | none | none | none | 0 | present | present |
| dijkstra-rc-2026w42-7.block | 0, 1, 2 | 0 | map, array | none | tagged | 1 | nil | nil |
| dijkstra-rc-2026w42-11.block | none | none | none | none | none | 0 | present | nil |

## A certifying block from local ChainSync

`dijkstra-rc-2026w45-23123.block` is lowercase hex of one block as the Musashi
node's local ChainSync sent it on 2026-11-17, the tag 24 payload of
`MsgRollForward` (wrapper and block), no trailing newline. The node runs the
ouroboros-leios `rc-2026w45` image, network magic 164, and its consensus pin
`1f2984cc9726f3c9f33a9e92298a6b3ce1237d88` sends a certifying block with the
certified endorser block's transactions spliced into its body
(`inlineCertifiedEbTxs` in `Ouroboros/Consensus/MiniProtocol/ChainSync/Server.hs`).
The header is the one on chain, so its `block_body_size` of 73 and its
`block_body_hash` describe the stored body, which held no transactions.

| file | slot | block | hash | bytes | tag | txs | why |
| --- | --- | --- | --- | --- | --- | --- | --- |
| dijkstra-rc-2026w45-23123.block | 501373 | 23123 | `1cb41ea9a58a86f7c19740b8f0a94c54ac02dd0ca60d74ee02802cc598fd0eff` | 7784 | 8 | 13 | a Leios certificate with its endorser block's thirteen transactions in a definite length list |

The hash, transaction hashes and certificate signers were read with Python's
`cbor2` and `hashlib` rather than with pallas.

## Endorser block bodies

Three files are endorser block bodies, each the `endorser_block` map from
transaction hash to transaction size in bytes, as leios-fetch delivered it,
written as lowercase hex with no trailing newline. Each body's blake2b-256 and
length are the `eb_hash` and `eb_size` of the `eb_announcement` in the header of
the block named beside it.
At ledger commit 7e72138b the same header position is `eb_references_announcement`,
the hash and size of the endorser block references rather than of the endorser block.

`dijkstra-17402.ebbody` was fetched on 2026-09-22 over leios-fetch from a node
of the chain above, cardano-node `afa091b4af2795d1d9c46e59145ed16127760f7b`, at
the point of the announcing slot and the announced hash. Block 17402 (chunk and
index 00344/7) announces it and `dijkstra8.block` certifies it.

`dijkstra-eb1.ebbody` and `dijkstra-eb2.ebbody` come from an earlier Musashi
chain, with network magic 164 like the chain above, under node release
`prototype-2026w35`, whose node pins cardano-ledger
`f3104f00f9819ba94de119c38bc3e0109982821f`. They were pulled over leios-fetch
from that chain's relay.
Their announcing headers were cut from the same chain's immutable database, at
chunk and index 00397/47 and 00368/27, and each header hash equals what that
node's own secondary index records for the block.

The counts, first keys and first sizes were read with a standalone CBOR walker
and Python's `hashlib.blake2b` rather than with pallas.

| file | announced at slot | announcing block | announcing header hash | bytes | blake2b-256 | transactions | first key | first size | why |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| dijkstra-eb1.ebbody | 429789 | 21507 | `abba50f39b31ca7ed67ebe72f588668073a66090a33504a76d9abbc1d6a9d3b5` | 37 | `f753a2b1e556780d36961a1cde7ba05ea3ff9a58047b03385d5242b5c4610b5c` | 1 | `a69f9fc581e5914a101a3e619f5ce64b6bce76721fd5eed0cbad0e0f6d411cc5` | 229 | the smallest body, one transaction |
| dijkstra-eb2.ebbody | 397855 | 19847 | `779e95c2816db83f41528b1b8260034f68c8f817c4f32edadc05de0fc16f22fb` | 1082 | `8f21f4531c3d5e6cf6939821221d01bc6c4f33c6470de4b1a852dd99ea19883d` | 30 | `455a00b521f35f2c0a6ff0a59296c3316de6219af206c13d2e95870f66541fec` | 200 | thirty transactions whose keys are not in sorted order |
| dijkstra-17402.ebbody | 371680 | 17402 | `b0e696b02f5c527b43eabf2149b71c7f9579b4e2db1dbe0c04fe67881cdb8aa9` | 8786 | `29694e6d204e586f170a1f4f75da3703cb86289d08e7eaea2def826a6dcd7e90` | 244 | `2bc50f5b4942ca304e39e7cd7f1c4261d85437ea5464b2d1a623f47790254a3d` | 201 | the body `dijkstra8.block` certifies, 244 transactions with keys not in sorted order |

`pallas-primitives` decodes and re-encodes each body, and `pallas-traverse`
asserts the blake2b-256 of `dijkstra-17402.ebbody`.

## Transactions cut from the chain

One file here is a single transaction rather than a whole block, read from the
chain in the same way the blocks above were, and not hand built.

| file | slot | block | transaction | what it carries |
| --- | --- | --- | --- | --- |
| `dijkstra-subtx.tx` | 853600 | `0c88b1e221beb608ed37dcfabed93a4a4e8f1ea0ec96f2d93b84c04816d5ddb4` | `74e2116ca6e0c809f156aa062a9d4ee8b156322618846f1bdea5d9ad7a206a12` | body keys 0, 1, 2, 13, 18, 23, where key 23 is `sub_transactions` and holds one sub transaction whose own body carries keys 0, 1, 11, 14, 18, so the file exercises `guards` at key 14 inside a sub transaction body |

The file is the transaction as it sat in the block, 728 bytes in the four
element `block_transaction` form, written as lowercase hex with no trailing
newline. Blake2b-256 over the body alone gives the transaction hash in the
table, and `pallas-traverse` asserts that.

## A transaction with several sub transactions

`dijkstra-sub-batch.tx` is transaction index 844 of the block at slot 368793,
header hash `4fec09635464d2bad932d7b07b7a1be7b766a8840030e313a87ba18c0259f130`,
as the utxorpc `FetchBlock` of a Dolos following that chain served it, with the
endorser block transactions written into the body. The file is the three
element mempool form, 1152 bytes, without the validity flag that Dolos wrote,
as lowercase hex with no trailing newline. Blake2b-256 over each body gives the
hashes below, and `pallas-traverse` asserts them.

| body | hash |
| --- | --- |
| transaction | `984e5de3a64b4ccfa6fc720efdc1a2c496ef0a8b593cf3bf23df4a395755a82c` |
| sub transaction 0 | `daa4f9bc268e895400c2f4edcef8e137efcf283062ff538412077613865758de` |
| sub transaction 1 | `94016a2d8436ce4c43fea0f58ddf225343ce56b0f06531ef2d0b8b06d7585477` |
| sub transaction 2 | `1701ab1f1abac7f789cb8f9bda8d7d554393edbc597c3811a9129894d89f1643` |
| sub transaction 3 | `d51fcf49a2cd80e49aa71db047b8d6d80a252bfc2bc196d941ec4eedfeaeecbd` |
| sub transaction 4 | `cb5757e09fe4e9fb349556c68db30abc24056a95b4ac4ac972b2c950822897b0` |

The bodies and hashes were read from the bytes with a standalone CBOR walker
and Python's `hashlib` rather than with pallas.

## A sub transaction output whose datum is in the top witnesses

`dijkstra-sub-output-top-datum.tx` is a transaction the Haskell ledger at
cardano-ledger `9df9f98cce86c5f2195142b2c02dd9b39dd9dc7c` accepted at slot
5179681 in its Dijkstra test harness, which then serialised it, written as
lowercase hex with no trailing newline. Its one sub transaction pays an output
locked by a datum hash, and the datum is in the top level witness set only.
The ledger accepts that because, when the batch runs no PlutusV3 or older
script, the datums a transaction may supply include the output datum hashes
of its sub transactions.

| transaction | bytes | body keys | witness keys | what it carries |
| --- | --- | --- | --- | --- |
| `73d919b0eaa7e106454451d8cafe6c494cf835f717004d7170d112d71aa43e17` | 496 | 0, 1, 2, 11, 23 | 0, 4 | the datum `182b` (the integer 43) at witness key 4, and sub transaction `1d249f2fe86ccf907db1ef5d1ff1b1b125e16d5a3ccd36a12a0c4406cd6fd255`, with witness key 0 only, whose output 0 carries datum hash `45262f40ee42b0f71855608c466ff80dec3728859a2de93ef71e56d9105510a6` |

The keys and hashes were read with Python's `cbor2` and `hashlib` rather than
with pallas.

## Transactions with indefinite length byte strings

Two transactions that write byte strings in the indefinite length form, from
the chain with the network magic and shelley genesis hash above, read from a
node running ouroboros-leios `prototype-2026w40a`. Each file is the three
element mempool form (body, witness set, auxiliary data), written as lowercase
hex with no trailing newline. Blake2b-256 over the body alone gives the
transaction hash in the table, and `pallas-primitives` asserts that.

| file | transaction | bytes | indefinite byte strings in the body | where | source |
| --- | --- | --- | --- | --- | --- |
| `dijkstra-indef-bytes1.tx` | `943a88c97f86522b2cda39d1d6bd076ea51a696e5ad41c41e4c6d38ce8f7dd50` | 751 | 11 | an input id, an output address, a guard key hash, a reference input id, two account keys, and in the sub transaction an input id, an output address, a guard key hash and two account keys | transaction index 137 of the ranking block at slot 3438997, `5b7dd1bd0349ff307d8fb13b826de4d8ab83ee7e41feb0d8d1c16cb0c208ee0f`, without its validity flag |
| `dijkstra-indef-bytes2.tx` | `b026c42a9cf28aff7ce8624487f4d2b8f45df93454ac0ea2842408c1673cce5c` | 646 | 7 | an input id, two output addresses, a reference input id, and in the sub transaction an input id and two output addresses | transaction index 4825 of endorser block `4e4706aa2d7ad04581588af6efc4065f151bbe2e283f7b806c6661121b730dc4`, from the node's endorser block database |

## Transactions with PlutusV4 witness scripts

Two files are transactions cut from block 8 of a local network run from the
`ghcr.io/input-output-hk/ouroboros-leios/cardano-node-testnet:rc-2026w42` image
(cardano-node 11.2.0.164, network magic 164, every hard fork at epoch 0), at
slot 353, header hash
`f1524fe85164dbf31cc26f019a751e5598e439c1f67a35c59ca8e4f2f126767b`. Each is the
transaction bytes exactly as the block holds them, in the four element `block_transaction`
form, written as lowercase hex with no trailing newline.

| file | index in block | transaction | bytes | witness keys | what it carries |
| --- | --- | --- | --- | --- | --- |
| `dijkstra-v4-witness.tx` | 0 | `931a78483ed17437655db1ad49b1920f4cef45b3c48c165acd42e6759933d358` | 380 | 0, 5, 8 | a spend from a PlutusV4 script, with the script at witness key 8 |
| `dijkstra-v4-sub-witness.tx` | 1 | `a9e1e0c39a9d4536ad2cd75c6eac0aead02300adfb12e013147c21cdb8156ada` | 579 | 0 | two sub transactions, the first with witness key 0 and the second with keys 5 and 8, so the PlutusV4 script is only in a sub transaction |

The script at key 8 is `450101002499` in both. The spans, witness keys and
hashes were read with Python's `cbor2` and `hashlib` rather than with pallas.

## Transaction rejections

One file is a node's answer to a rejected submission, the `MsgRejectTx` message
of node-to-client local tx submission exactly as it came out of the node, as
lowercase hex with no trailing newline. It was captured on Musashi (network
magic 164) on 2026-11-10 at 15:05:56 UTC, from a `cardano-node` 11.2.0.164 built
from IntersectMBO/cardano-node `leios-prototype` at `7b8ca5a17` (cardano-ledger
`9df9f98cc`), with a `socat -x -v` proxy between a client and the node socket.
The client submitted the transaction tagged with era 6; the node answered for
era 7. That is the hard fork combinator at work: a transaction from another era
is re-encoded and decoded again as one of the ledger's current era, then
validated by that era's ledger, so the failures are Dijkstra's
(ouroboros-consensus `matchTx` in `Ouroboros/Consensus/HardFork/Combinator/InjectTxs.hs`,
commit `87f0fd0a3`).

| file | transaction | bytes | what it carries |
| --- | --- | --- | --- |
| `dijkstra-all-inputs-spent.reject` | `57afe39aa7272904411200f61189f1ac5a066f1cc7ccae5b847af592f6a87813` | 8 | `[2, [[7, [[3]]]]]`: `MsgRejectTx` for era 7 with a single `AllInputsAreSpent` mempool failure, every input of the transaction being already spent |

## Fixtures built rather than cut

Four files here are hand built CBOR, for shapes no block on this chain
reaches. Each is written by a builder in `pallas-traverse`, and a test there
asserts the file is byte for byte what that builder writes, so the file and
the builder cannot drift apart.

| file | what it is |
| --- | --- |
| `proposal-param-change-key0.hex` | a `proposal_procedure` whose parameter change sets key 0, a key every era since Shelley has |
| `proposal-param-change-key48.hex` | the same with key 48, `max_ref_script_size_per_endorser_block`, which only this era has |
| `dijkstra-proposal.tx` | a `block_transaction` carrying the key 48 proposal at body key 20 |
| `dijkstra-scripts.tx` | a `block_transaction` carrying a guard clause in its witness set, the same clause and a PlutusV4 script in its auxiliary data, and a PlutusV4 reference script on its output |

The two proposal files are read by `pallas-primitives` and by
`pallas-traverse`, and the two transaction files by `pallas-utxorpc`, so one
set of bytes serves every crate that needs the shape.

## Musashi headers

Headers from the Musashi chain of the w49 respin, whose node hashes a header
over the bytes of its body followed by the bytes of its signature. Each file
is lowercase hex of the header CBOR, no trailing newline, cut from the block
at the chunk, offset and length below in the relay's ImmutableDB snapshot.
The four headers hold each pairing of the Leios certificate flag and the
endorser block announcement.

| | |
| --- | --- |
| network | Musashi, w49 respin |
| source | `https://leios2-rel-b-1.play.dev.cardano.org/leios.tar.zst`, last modified 2026-12-07 15:00:58 GMT |
| snapshot sha256 | `14217841a1174b45e88843e87495e238545332a41d0f8cf63ea4d592e4ebac76` |

| file | slot | block | chunk | offset | block bytes | header bytes | hash | why |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| musashi-9727.header | 194421 | 9727 | 00180 | 0 | 862 | 855 | `70632ec964aec93cbb5dc3bf117d55653271b026fab4aaa9546b938cf1d679de` | neither a certificate nor an announcement |
| musashi-11726.header | 241406 | 11726 | 00223 | 272754 | 899 | 892 | `f44a6322824ace73cf32a5d41a9bee626fe411a72281fb45c24f6c02500ebcb8` | an announcement without a certificate |
| musashi-12504.header | 259272 | 12504 | 00240 | 178744 | 964 | 893 | `7cf9ed50010f3de587102db638074267c7a7f74a2d07a8d590e7fdf46a739669` | a Leios certificate and an announcement |
| musashi-13449.header | 281136 | 13449 | 00260 | 902648 | 928 | 856 | `896c99d299ca0cc0127140bac646fb58cb23539aee3ecef9bba94674590db0e3` | a Leios certificate without an announcement |

Each hash is the node's reading below, and the previous hash of the next
block in the snapshot equals it.

### Header readings

`musashi-header-readings.txt` holds the node's reading of each header above,
one line per header, its first line naming the columns. Each column after the
name is the CBOR, as lowercase hex, of one field the Leios header reader of
the Haskell ledger gives, with the VRF certificate and the operational
certificate taken apart into their fields. `version` is the header version
info, `leios_cert` the certificate flag, and `eb` the endorser block
announcement, or CBOR null when the header announces none. The
`leader_value` and `nonce_value` columns are the ledger's `vrfLeaderValue`
and `vrfNonceValue` of the VRF output. The last two columns are the body
signature and the header hash.

| | |
| --- | --- |
| reader | `Cardano.Protocol.Leios.BlockHeader` |
| ledger commit | `7e72138b4b4979d6b3159ea5c3adcd2c290f9e7f` |
| producer | the reference writer image tagged `0328738c8e32-7e72138b4b49-4c90ae79ad05`, the hash of its sources, the ledger commit and the hash of its toolchain |
| image digest | `sha256:b63102fd278115783ec42a2c987375c8d1e6b6bdb929191d2ba8ec8bc134a018` |

## A parameter change proposal

`dijkstra-param-change.tx` is transaction 0 of block 22625 at slot 488445,
header hash `89602eddedd1d817053e4f850c58bf663ffecf5a75d1e8d9911fd3999ee4a8a5`,
of a network whose nodes run the ouroboros-leios `rc-2026w42` release, with
network magic 164 and system start 2026-10-18. The block was fetched over
utxorpc `FetchBlock` and blake2b-256 of its header gives the hash above. The
file is the transaction's 3072 bytes exactly as the block holds them, in the
four element `block_transaction` form, written as lowercase hex with no
trailing newline.

| transaction | body keys | witness keys | what it carries |
| --- | --- | --- | --- |
| `a1f781c4c4bb5c380fd0331cfc3ca3b4a3740491e274dcf8e58b0fe459a0d479` | 0, 1, 2, 11, 13, 16, 17, 20 | 0, 5, 7 | one proposal at body key 20, a parameter change setting keys 45 and 46 to 308000 and 2000000 under guardrail script `e3172285605e502bde008a7efe2b2eec516958b7bae911947a5c9373`, with a deposit of 100000000000 |

The keys, values and hashes were read with Python's `cbor2` and `hashlib`
rather than with pallas.

## rc-2026w42 blocks

Two blocks from a private devnet, as lowercase hex of the block exactly as the
node's volatile database stored it, wrapper and all, no trailing newline.

| | |
| --- | --- |
| node release | ouroboros-leios `rc-2026w42`, cardano-node 11.2.0.164 rev `2d6a2a66` |
| config | `demo/proto-devnet` of that tag (commit `49f7c4a2`), network magic 164, every hard fork at epoch 0 |
| ledger commit | `9df9f98cce86c5f2195142b2c02dd9b39dd9dc7c`, the ledger that node pins |

| file | slot | block | hash | bytes | tag | txs | why |
| --- | --- | --- | --- | --- | --- | --- | --- |
| dijkstra-rc-2026w42-7.block | 245 | 7 | `0d88c2182f7b6f1c2796677109d918c430538bf6b4df11c1ebf29a94243a3cd6` | 5706 | 8 | 1 | a transaction paying 126 outputs in both forms |
| dijkstra-rc-2026w42-11.block | 413 | 11 | `f2fccd6e970425d1403101bc6553a4fb6a548a27d465fd29ae4c2ab11992b204` | 911 | 8 | 0 | a Leios certificate without an announcement |

The Haskell ledger at that commit decoded each block with its Dijkstra block
decoder and read the hash above, the header version info as highest supported
major version 12 and software tag 0, block 7's one input as
`9786e790..f24f#0` and its first output as 100000000 lovelace to
`601597b3..85c5`, and block 11's certificate signers as `e0`.

## A guarding redeemer

`dijkstra-guarding-redeemer.tx` is a transaction whose witness set was
generated from the Dijkstra CDDL of cardano-ledger
`9df9f98cce86c5f2195142b2c02dd9b39dd9dc7c`, under a body with no inputs, no
outputs and a zero fee and with null auxiliary data, written as lowercase hex
with no trailing newline. The ledger at that commit decodes the transaction
and reads two redeemers from witness key 5.

| tag | purpose | index | memory | steps |
| --- | --- | --- | --- | --- |
| 3 | withdrawing | 2498742861 | 7394972775039390592 | 4455026327047478000 |
| 6 | guarding | 3723616606 | 7982482519345238718 | 8267307830042052150 |

The purposes, indexes and units are the ledger's own print of the decoded
witness set, and the tags were read from the bytes with a standalone CBOR
walker rather than with pallas.

## cardano-node 12.0.1 blocks

Three blocks captured from a local single-pool `cardano-node 12.0.1` network
over node-to-node ChainSync and BlockFetch, stored as lowercase hex of the
block exactly as the node sent it (wrapper and all), with no trailing newline.

| | |
| --- | --- |
| network | local single-pool testnet, network magic 42, `PraosMode`, every hard fork at epoch 0 |
| node release | `cardano-node 12.0.1` (`linux-aarch64`, git rev `3d11801b2dbec354dfcd66943981f553a6b0093b`, software tag `0x000c0110` / `786704`) |
| cli release | `cardano-cli 12.0.0.0` |
| container image | `ghcr.io/intersectmbo/cardano-node:12.0.1` |
| image digest | `sha256:59b2367e8cc48bc83c4958be8afa147346eb8d33325fb7aaccdd510783eb7c28` |

Each block hash was checked against the node's own `AddedToCurrentChain` log
entry and against the `prev_hash` of the following block on chain. Each
transaction hash was checked against `cardano-cli dijkstra transaction txid`
(or `sub-transaction txid`) and against the live UTxOs reported by
`cardano-cli dijkstra query utxo`.

| file | slot | block | hash | bytes | tag | txs | why |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `dijkstra-node12-empty.block` | 59 | 1 | `ef1f7af884c9c9f56bd128758b4183f4f47c00b559957e1c9bb407f3e1ab53ff` | 861 | 8 | 0 | an empty Dijkstra block with a non-empty `prev_hash` |
| `dijkstra-node12-payment.block` | 116 | 30 | `d299d0efd16fc5fa11ffb53dee6b44b5b71bc0009db84c24d9b871ca19f9aff0` | 1101 | 8 | 1 | a plain payment transaction |
| `dijkstra-node12-subtx.block` | 189 | 64 | `2cc49b62ff5b0539952b403e9e88e3bca8e9d8a94f7e0ced71186bfc031da86e` | 1368 | 8 | 1 | a transaction carrying a native `sig` guard script and one signed sub-transaction |

| file | transaction | fee | inputs | outputs | features |
| --- | --- | --- | --- | --- | --- |
| `dijkstra-node12-payment.block` | `ef3dad13b1a39363b32a2644287d2063b694a26805fc184feb36e5fd1bcee3b3` | 200000 | `f64f85454c3aafb73e5ef0ccc0aa1ad77a0dee8ba69801ab0c9f6a9c6c3516a2#0` | `10000000` lovelace to `addr_test1vzdnka40jfhq726wyyf6wcqlujekc26406khwfwc5me03rc9p6y5z`, `224989800000` lovelace to `addr_test1vpl2uszgmw7ncmlf762rta58epqhys99tzr5a2t85r25v2q86q3d5` | plain payment |
| `dijkstra-node12-subtx.block` | `365b427b4ae449936d6b0e40f471302fee837156d558b8cc88e183ff23c2fe3d` | 300000 | `ef3dad13b1a39363b32a2644287d2063b694a26805fc184feb36e5fd1bcee3b3#1` | `224989500000` lovelace to `addr_test1vpl2uszgmw7ncmlf762rta58epqhys99tzr5a2t85r25v2q86q3d5` | native `sig` guard for key hash `7eae4048dbbd3c6fe9f69435f687c8417240a558874ea967a0d54628`, signed sub-transaction `d8f0373a5985a78f319d87e5c4844a9cc6dd65f0c0bccd8d418fed16609fa6eb` |
| `dijkstra-node12-subtx.block` (sub-tx 0) | `d8f0373a5985a78f319d87e5c4844a9cc6dd65f0c0bccd8d418fed16609fa6eb` | none | `ef3dad13b1a39363b32a2644287d2063b694a26805fc184feb36e5fd1bcee3b3#0` | `4000000` lovelace to `addr_test1vzdnka40jfhq726wyyf6wcqlujekc26406khwfwc5me03rc9p6y5z`, `6000000` lovelace to `addr_test1vpl2uszgmw7ncmlf762rta58epqhys99tzr5a2t85r25v2q86q3d5` | embedded signed sub-transaction |
