## Anchor Core NFT Staking

A non-custodial Solana NFT staking program built with Anchor and Metaplex Core (`mpl-core`). Instead of transferring NFTs into a program-owned vault or escrow account, staked assets stay directly in the owner's wallet and are locked in place on-chain using Metaplex Core plugins.

### How It Works

- **Non-Custodial Locking (`FreezeDelegate`):** When an NFT is staked, the program attaches (or updates) a `FreezeDelegate` plugin with `frozen: true`, preventing transfers while keeping ownership in the user's wallet.
- **On-Chain Staking State (`Attributes`):** Staking metadata (`staked`, `staked_at`, and `last_claimed_at`) is stored directly on the Core asset via the `Attributes` plugin, while the collection's `Attributes` plugin maintains a live `total_staked` counter.
- **Program Authority PDA:** A per-collection `update_authority` PDA (`["update_authority", collection]`) acts as the collection's update authority and signs CPI calls to Metaplex Core (`UpdatePluginV1`, `UpdateCollectionPluginV1`, etc.).
- **Reward Calculation & Claiming:** Rewards are minted from a program-controlled `rewards_mint` PDA using `rewards_bps` and the number of full days elapsed (`86,400` seconds/day). Tracking `last_claimed_at` separately from `staked_at` lets users claim accrued rewards mid-stake without unstaking or resetting their freeze period.

### Program Instructions

- **`create_collection`:** Creates a Metaplex Core collection with the `update_authority` PDA and initializes its `Attributes` plugin with `total_staked = "0"`.
- **`mint_asset`:** Mints a new Metaplex Core NFT belonging to the collection.
- **`initialize`:** Initializes the staking `Config` PDA (`rewards_bps`, `freeze_period` in days) and the SPL `rewards_mint` PDA with `Config` as mint authority.
- **`stake`:** Marks the asset as staked (`staked = "true"`, `staked_at`, `last_claimed_at`), freezes it via `FreezeDelegate`, and increments the collection's `total_staked` attribute.
- **`claim_rewards`:** Calculates days elapsed since `last_claimed_at`, mints the accrued SPL reward tokens to the owner's ATA, and updates `last_claimed_at` while keeping the NFT staked and frozen.
- **`unstake`:** Verifies that `freeze_period` has elapsed since `staked_at`, mints any remaining unclaimed rewards, resets the asset's staking attributes, thaws the asset (`FreezeDelegate { frozen: false }`), and decrements `total_staked`.
- **`burn_staked_nft`:** Verifies that `freeze_period` has elapsed, mints remaining rewards to the owner, decrements collection `total_staked`, thaws the asset, and permanently burns it via Metaplex Core's `BurnV1` instruction.

## Tech Stack & Versions

- **Anchor:** `0.31.1`
- **mpl-core:** `0.11.1`
- **Solana CLI (Agave):** `4.2.2` (using `platform-tools` `v1.57` for Rust `edition2024` transitive dependency compatibility)

## Project Structure

```text
anchor-core-NFT-staking/
├── Anchor.toml                         # Anchor workspace & localnet cluster config
├── Cargo.toml                          # Rust workspace manifest
├── package.json                        # TypeScript test dependencies
├── assets/
│   └── test-results.jpg                # Localnet test run output screenshot
├── programs/
│   └── anchor-core-staking/
│       ├── Cargo.toml                  # Program dependencies (anchor-lang, anchor-spl, mpl-core)
│       └── src/
│           ├── lib.rs                  # Program entrypoint & instruction dispatch
│           ├── constants.rs            # Shared constants
│           ├── error.rs                # Custom Anchor error codes
│           ├── state/                  # Program account state (Config)
│           └── instructions/           # Modular instruction handlers
│               ├── mod.rs
│               ├── create_collection.rs
│               ├── mint_asset.rs
│               ├── initialize.rs
│               ├── stake.rs
│               ├── claim_rewards.rs
│               ├── unstake.rs
│               └── burn_staked_nft.rs
└── tests/
    └── anchor-core-staking.ts          # End-to-end Mocha/Chai + Umi test suite
```

## Testing

This project uses **Surfpool** for localnet testing. Because staking rewards and freeze periods depend on elapsed on-chain time (`Clock::get()?.unix_timestamp`), the test suite uses Surfpool's `surfnet_timeTravel` JSON-RPC method to fast-forward the validator clock without waiting in real time.

### What the Test Suite Verifies

1. Creating a Metaplex Core collection and verifying `total_staked` initializes to `"0"`.
2. Minting a Core NFT into the collection.
3. Initializing the staking `Config` (`10000` bps, `7`-day freeze period) and `rewards_mint`.
4. Staking the NFT and verifying `total_staked` increments to `"1"`.
5. Confirming `unstake` fails with `FreezePeriodNotElapsed` before the 7-day freeze period ends.
6. Time-traveling 8 days into the future via `surfnet_timeTravel`.
7. Calling `claim_rewards` without unstaking and verifying the user's SPL reward balance increases.
8. Unstaking the NFT, verifying rewards are minted, and confirming `total_staked` decrements back to `"0"`.
9. Minting, staking, time-traveling past the freeze period, and calling `burn_staked_nft` — verifying rewards increase, `total_staked` returns to `"0"`, and the burned Core asset is truncated to `Key::Uninitialized`.

### Build & Run Tests

```bash
anchor build --no-idl -- --tools-version v1.57
anchor idl build -o target/idl/anchor_core_staking.json -t target/types/anchor_core_staking.ts
anchor test --skip-build
```

### Test Output

![Test Results](assets/test-results.jpg)
