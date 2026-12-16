# Sources

`pallas-plutus` is an independent implementation of Untyped Plutus Core for Cardano. Contributions
to this crate must be written only from the following sources:

- The Plutus Core specification in `IntersectMBO/plutus` at tag `1.73.0.0`, under
  `doc/plutus-core-spec/` (`untyped-grammar.tex`, `untyped-cek-machine.tex`, `builtins.tex`,
  `flat-serialisation.tex`, `data-cbor.tex`, and the `cardano/` folder).
- The Cardano Improvement Proposals (CIPs) that define builtins and encodings:
  CIP-35, CIP-42, CIP-49, CIP-58, CIP-85, CIP-101, CIP-109, CIP-121, CIP-122, CIP-123, CIP-127,
  CIP-132, CIP-133, CIP-138, CIP-153, and CIP-381.
- IOG's Haskell reference in `IntersectMBO/plutus` at tag `1.73.0.0`:
  `plutus-core/`, `plutus-ledger-api/`, `plutus-conformance/`, and the cost-model data under
  `plutus-core/cost-model/data/`.
- The Pallas workspace, except `pallas-validate/src/phase2/evaluator.rs`.

## Sources you must not consult

Do not read or copy from any other Plutus Core evaluator when contributing to this crate, including:

- `amaru-uplc` in any version (including cached copies under `~/.cargo/registry` and `target/doc`);
- `pragma-org/uplc`;
- `txpipe/uplc-turbo`;
- Aiken's `uplc` crate;
- Plutus Core evaluators in other languages.

Pull requests touching `pallas-plutus` should end with a `Sources:` list naming the specification
sections, CIPs, and reference files used.
