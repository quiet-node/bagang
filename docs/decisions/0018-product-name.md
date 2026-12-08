# ADR-0018: Product name: Bagang

- **Status:** Accepted
- **Date:** 2026-12-05
- **Amended:** 2026-12-06, the repository stays under `quiet-node` and the tap follows it, a crates.io reservation, two claims marked as not confirmed ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-08, the owner replaces Homebrew with an install script in this repository ([ADR-0022](0022-release-pipeline.md) decision 1, #11) (decisions 2 and 5)

## Context

The product needs one name. It becomes the program and its command, the service that keeps it running ([ADR-0015](0015-packaging-and-running.md)), the data folder ([ADR-0017](0017-data-folder-backups-and-upgrades.md)), the environment variable that carries a key ([ADR-0016](0016-local-address-and-finding-the-engine.md)), and the prefix of every agent key ([ADR-0005](0005-agent-keys.md)). A name that is built into each owner's setup is costly to change later.

The name comes from the Vietnamese folk tale "Cây khế" (the starfruit tree). A bird eats the fruit and tells the younger brother: "Ăn một quả, trả cục vàng, may túi ba gang, mang đi mà đựng" (eat one fruit, pay one piece of gold, sew a three-span bag and bring it to carry the gold). "Ba gang" means three hand spans. In one recorded version the elder brother loads too much and drowns at sea. The bag is a limit set before the gold is touched, which is what the engine does for money and for agents.

The following was checked on 2026-12-05. It is a search, not a lawyer's opinion. Two claims could not be confirmed later and are marked as such.

- **Package registries.** `bagang` is not taken as a Homebrew formula or cask, on crates.io, on npm, or on PyPI. No command of that name exists on the development Mac.
- **Accounts and web addresses.** The GitHub account `bagang` is taken. `bagang.com` has been registered since 2006. `bagang.dev`, `.app`, `.io`, `.sh`, `.ai`, `.org`, and `.net` are not registered.
- **United States trademarks.** The USPTO search returns one record, "#BAGANG" for clothing, abandoned in 2019. No live mark was found.
- **Trademarks elsewhere (not confirmed).** The WIPO Global Brand Database returns ten records. In Singapore, "bagang" is registered to WeCash (Asia Pacific) Pte. Ltd. in classes 9, 35, and 36, which cover software, business services, and financial services (two registrations, both from 2019). In Vietnam, the same owner filed the mark twice in the same classes, and Công ty cổ phần đầu tư BFIW filed "BAGang" in classes 9, 35, 36, 38, and 42; the database shows the status of these three as unknown. The remaining records cover bags, clothing, and a café in Vietnam, and a cultural body in Malaysia.
- **Products with the name (not confirmed).** A page from the Vietnamese wallet MoMo describes BaGang as a finance application for short-term loans. No such application appeared in a search of the Vietnamese App Store. The address `bagang.vn` redirects to 3Gang, a Vietnamese application for managing personal wealth and investing.
- **Other meanings.** In several languages of the Philippines the word means "molar" or "neck". It is also a short name for a Chinese steel maker, Ba Yi Iron and Steel.

## Decision

1. **The product is named Bagang.** The program and its command are `bagang`.
2. **The install script installs the program as `bagang`.** There is no Homebrew formula ([ADR-0022](0022-release-pipeline.md) decision 1).
3. **The clash in Vietnam and Singapore is accepted.** The name is held there by others for finance software. Version 1 serves the United States only ([product requirements](../prd/product-requirements.md)), where no live mark was found. If the owner of a mark objects, or the product enters those markets, the question is handled then.
4. **The names that depend on it are recorded where they are used.** The key variable `BAGANG_API_KEY` and the file `settings.json` are in ADR-0016, the data folder `bagang` in ADR-0017, and the key prefixes in ADR-0005.
5. **The repository stays under the `quiet-node` account in version 1, and the install script is served from it** until the domain `bagang.dev` exists ([ADR-0022](0022-release-pipeline.md) decision 13).

## Alternatives considered

- **A name with no finance trademark in any country.** This was the recommendation, because Vietnam is a likely later market and a rename breaks every owner's setup. The owner of the project judged the risk small beside the fit of the name and chose to accept it.
- **`mandate`.** The word used for an agent's authority in Google's AP2 agent payments protocol. It is a common word, hard to own and hard to search for, and it was passed over.
- **`clam`, `shroff`, `penates`, `trituc`, and other candidates.** Each was free on Homebrew. None matched the meaning of the chosen name as well, and none had been through the worldwide trademark search.

## Consequences

- A later rename would change the command, the service, the data folder, the environment variable, and the key prefix, and would break each owner's agent settings.
- The name may not be usable for the product in Singapore, and possibly not in Vietnam.
- People in Vietnam may connect the name with a loan application or with 3Gang.
- The GitHub account and the `.com` address of the same name are not available, so the project lives under the `quiet-node` account and the web address needs another form of the name.
- Outside Vietnam the name needs one line of explanation.

## Open items

- The web address.
- Reserving the name `bagang` on crates.io with a placeholder publish. It is not reserved on npm or PyPI unless the project is packaged there.
- Confirming the two claims marked as not confirmed: the trademark records in Singapore and Vietnam, and the absence of a finance application of that name in the Vietnamese App Store. Record numbers or screenshots from a manual search of the WIPO and IPOS databases go in this record.
- Whether to apply for a United States trademark.
