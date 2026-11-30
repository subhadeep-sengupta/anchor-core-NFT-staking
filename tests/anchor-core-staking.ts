import * as anchor from "@coral-xyz/anchor";
import { Program } from "@coral-xyz/anchor";
import { AnchorCoreStaking } from "../target/types/anchor_core_staking";
import { SystemProgram } from "@solana/web3.js";
import { fetchCollectionV1, MPL_CORE_PROGRAM_ID, mplCore } from "@metaplex-foundation/mpl-core";
import { ASSOCIATED_TOKEN_PROGRAM_ID, getAssociatedTokenAddressSync, TOKEN_PROGRAM_ID } from "@solana/spl-token";
import { assert } from "chai";
import { publicKey } from "@metaplex-foundation/umi";
import { createUmi } from "@metaplex-foundation/umi-bundle-defaults";


const MILLISECONDS_PER_DAY = 86400000;
const REWARDS_BPS = 10000;
const FREEZE_PERIOD_IN_DAYS = 7;
const TIME_TRAVEL_IN_DAYS = 8;

describe("anchor-core-staking", () => {
  // Configure the client to use the local cluster.
  const provider = anchor.AnchorProvider.env();
  anchor.setProvider(provider);

  const program = anchor.workspace.anchorCoreStaking as Program<AnchorCoreStaking>;

  // Generate a keypair for the collection
  const collectionKeypair = anchor.web3.Keypair.generate();

  // Find the update authority for the collection (PDA)
  const updateAuthority = anchor.web3.PublicKey.findProgramAddressSync(
    [Buffer.from("update_authority"), collectionKeypair.publicKey.toBuffer()],
    program.programId
  )[0];

  // Generate a keypair for the nft asset
  const nftKeypair = anchor.web3.Keypair.generate();

  // Find the config account (PDA)
  const config = anchor.web3.PublicKey.findProgramAddressSync(
    [Buffer.from("config"), collectionKeypair.publicKey.toBuffer()],
    program.programId
  )[0];

  // Find the rewards mint account (PDA)
  const rewardsMint = anchor.web3.PublicKey.findProgramAddressSync(
    [Buffer.from("rewards_mint"), config.toBuffer()],
    program.programId
  )[0];

  // Helper function to advance time with Surfpool 
  async function advanceTime(params: { absoluteEpoch?: number; absoluteSlot?: number; absoluteTimestamp?: number }): Promise<void> {
    const rpcResponse = await fetch(provider.connection.rpcEndpoint, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "surfnet_timeTravel",
        params: [params],
      }),
    });

    const result = await rpcResponse.json() as { error?: any; result?: any };
    if (result.error) {
      throw new Error(`Time travel failed: ${JSON.stringify(result.error)}`);
    }

    await new Promise((resolve) => setTimeout(resolve, 1000));
  }

  // ── UMI instance for fetching Core accounts ──────────────────────────
  const umi = createUmi(provider.connection.rpcEndpoint).use(mplCore());

  /**
   * Fetch the `total_staked` attribute from the collection's Attributes plugin.
   * Returns the string value (e.g. "0", "1", "2").
   */
  async function getCollectionTotalStaked(): Promise<string> {
    const collection = await fetchCollectionV1(
      umi,
      publicKey(collectionKeypair.publicKey.toBase58())
    );

    // The Attributes plugin stores key-value pairs in an `attributeList`
    const attrs = (collection as any).attributes?.attributeList
      ?? (collection as any).pluginHeader?.attributes?.attributeList
      ?? null;

    if (!attrs) {
      throw new Error("Attributes plugin not found on collection");
    }

    const entry = attrs.find((a: any) => a.key === "total_staked");
    if (!entry) {
      throw new Error("'total_staked' attribute not found on collection");
    }
    return entry.value;
  }

  it("Create a collection", async () => {
    const collectionName = "Test Collection";
    const collectionUri = "https://example.com/collection";
    const tx = await program.methods.createCollection(collectionName, collectionUri)
      .accountsPartial({
        payer: provider.wallet.publicKey,
        collection: collectionKeypair.publicKey,
        updateAuthority,
        systemProgram: SystemProgram.programId,
        mplCoreProgram: MPL_CORE_PROGRAM_ID,
      })
      .signers([collectionKeypair])
      .rpc();
    console.log("\nYour transaction signature", tx);
    console.log("Collection address", collectionKeypair.publicKey.toBase58());

    // ── Verify total_staked initialized to "0" ──
    const totalStaked = await getCollectionTotalStaked();
    console.log("Collection total_staked after create:", totalStaked);
    assert.equal(totalStaked, "0", "total_staked should be '0' after collection creation");
  });

  it("Mint an NFT", async () => {
    const nftName = "Test NFT";
    const nftUri = "https://example.com/nft";
    const tx = await program.methods.mintAsset(nftName, nftUri)
      .accountsPartial({
        user: provider.wallet.publicKey,
        asset: nftKeypair.publicKey,
        collection: collectionKeypair.publicKey,
        updateAuthority,
        systemProgram: SystemProgram.programId,
        mplCoreProgram: MPL_CORE_PROGRAM_ID,
      })
      .signers([nftKeypair])
      .rpc();
    console.log("\nYour transaction signature", tx);
    console.log("NFT address", nftKeypair.publicKey.toBase58());
  });

  it("Initialize Config", async () => {
    const tx = await program.methods.initialize(REWARDS_BPS, FREEZE_PERIOD_IN_DAYS)
      .accountsPartial({
        admin: provider.wallet.publicKey,
        collection: collectionKeypair.publicKey,
        updateAuthority,
        config,
        rewardsMint,
        systemProgram: SystemProgram.programId,
        tokenProgram: TOKEN_PROGRAM_ID,
      })
      .rpc();
    console.log("\nYour transaction signature", tx);
    console.log("Config address", config.toBase58());
    console.log("Rewards BPS", REWARDS_BPS);
    console.log("Freeze period in days", FREEZE_PERIOD_IN_DAYS);
    console.log("Rewards mint address", rewardsMint.toBase58());
  });

  it("Stake an NFT", async () => {
    const tx = await program.methods.stake()
      .accountsPartial({
        owner: provider.wallet.publicKey,
        updateAuthority,
        config,
        asset: nftKeypair.publicKey,
        collection: collectionKeypair.publicKey,
        systemProgram: SystemProgram.programId,
        mplCoreProgram: MPL_CORE_PROGRAM_ID,
      })
      .rpc();
    console.log("\nYour transaction signature", tx);

    // ── Verify total_staked incremented to "1" ──
    const totalStaked = await getCollectionTotalStaked();
    console.log("Collection total_staked after stake:", totalStaked);
    assert.equal(totalStaked, "1", "total_staked should be '1' after staking one NFT");
  });

  it("Try to unstake an NFT before the freeze period ends", async () => {
    // Get the user rewards ATA account
    const userRewardsAta = getAssociatedTokenAddressSync(rewardsMint, provider.wallet.publicKey, false, TOKEN_PROGRAM_ID, ASSOCIATED_TOKEN_PROGRAM_ID);
    try {
      const tx = await program.methods.unstake()
        .accountsPartial({
          owner: provider.wallet.publicKey,
          updateAuthority,
          config,
          rewardsMint,
          userRewardsAta,
          asset: nftKeypair.publicKey,
          collection: collectionKeypair.publicKey,
          mplCoreProgram: MPL_CORE_PROGRAM_ID,
          systemProgram: SystemProgram.programId,
          tokenProgram: TOKEN_PROGRAM_ID,
          associatedTokenProgram: ASSOCIATED_TOKEN_PROGRAM_ID,
        })
        .rpc();
      throw new Error(`Unstake should have failed before freeze period elapsed, but succeeded with tx: ${tx}`);
    } catch (err) {
      if (err instanceof anchor.AnchorError && err.error.errorCode.code === "FreezePeriodNotElapsed") {
        console.log("\nUnstake failed as expected:", err.error.errorMessage);
      } else {
        throw err;
      }
    }
  });

  it("Time travel to the future", async () => {
    // Use on-chain clock, not local machine clock — they diverge after time manipulation
    const slot = await provider.connection.getSlot();
    const onChainTime = await provider.connection.getBlockTime(slot);

    // onChainTime is in SECONDS, surfnet_timeTravel expects MILLISECONDS
    const targetTimestamp = (onChainTime! + TIME_TRAVEL_IN_DAYS * 86400) * 1000;

    await advanceTime({ absoluteTimestamp: targetTimestamp });
    console.log("\nTime traveled in days:", TIME_TRAVEL_IN_DAYS);
  });

  it("Claim rewards without unstaking", async () => {
    // Get the user rewards ATA account
    const userRewardsAta = getAssociatedTokenAddressSync(
      rewardsMint,
      provider.wallet.publicKey,
      false,
      TOKEN_PROGRAM_ID,
      ASSOCIATED_TOKEN_PROGRAM_ID
    );

    // Fetch balance before claiming
    let balanceBefore = 0;
    try {
      balanceBefore = (
        await provider.connection.getTokenAccountBalance(userRewardsAta)
      ).value.uiAmount ?? 0;
    } catch {
      // ATA doesn't exist yet — balance is 0
      balanceBefore = 0;
    }

    const tx = await program.methods
      .claimRewards()
      .accountsPartial({
        owner: provider.wallet.publicKey,
        updateAuthority,
        config,
        rewardsMint,
        userRewardsAta,
        asset: nftKeypair.publicKey,
        collection: collectionKeypair.publicKey,
        mplCoreProgram: MPL_CORE_PROGRAM_ID,
        systemProgram: SystemProgram.programId,
        tokenProgram: TOKEN_PROGRAM_ID,
        associatedTokenProgram: ASSOCIATED_TOKEN_PROGRAM_ID,
      })
      .rpc();

    console.log("\nClaim rewards tx signature", tx);

    const balanceAfter = (
      await provider.connection.getTokenAccountBalance(userRewardsAta)
    ).value.uiAmount ?? 0;

    console.log("Balance before claim:", balanceBefore);
    console.log("Balance after claim: ", balanceAfter);
    console.log("Rewards claimed:     ", balanceAfter - balanceBefore);

    // Rewards should have increased
    assert.isAbove(
      balanceAfter,
      balanceBefore,
      "Balance should increase after claiming rewards"
    );
  });

  it("Unstake an NFT", async () => {
    // Get the user rewards ATA account
    const userRewardsAta = getAssociatedTokenAddressSync(rewardsMint, provider.wallet.publicKey, false, TOKEN_PROGRAM_ID, ASSOCIATED_TOKEN_PROGRAM_ID);
    const tx = await program.methods.unstake()
      .accountsPartial({
        owner: provider.wallet.publicKey,
        updateAuthority,
        config,
        rewardsMint,
        userRewardsAta,
        asset: nftKeypair.publicKey,
        collection: collectionKeypair.publicKey,
        mplCoreProgram: MPL_CORE_PROGRAM_ID,
        systemProgram: SystemProgram.programId,
        tokenProgram: TOKEN_PROGRAM_ID,
        associatedTokenProgram: ASSOCIATED_TOKEN_PROGRAM_ID,
      })
      .rpc();
    console.log("\nYour transaction signature", tx);
    console.log("User rewards balance", (await provider.connection.getTokenAccountBalance(userRewardsAta)).value.uiAmount);

    // ── Verify total_staked decremented back to "0" ──
    const totalStaked = await getCollectionTotalStaked();
    console.log("Collection total_staked after unstake:", totalStaked);
    assert.equal(totalStaked, "0", "total_staked should be '0' after unstaking the only staked NFT");
  });

  it("Burn a staked NFT", async () => {
    const burnNftKeypair = anchor.web3.Keypair.generate();

    // 1. Mint a fresh NFT to stake and burn
    await program.methods
      .mintAsset("Burn NFT", "https://example.com/burn-nft.json")
      .accountsPartial({
        user: provider.wallet.publicKey,
        asset: burnNftKeypair.publicKey,
        collection: collectionKeypair.publicKey,
        updateAuthority,
        systemProgram: SystemProgram.programId,
        mplCoreProgram: MPL_CORE_PROGRAM_ID,
      })
      .signers([burnNftKeypair])
      .rpc();

    // 2. Stake it
    await program.methods
      .stake()
      .accountsPartial({
        owner: provider.wallet.publicKey,
        updateAuthority,
        config,
        asset: burnNftKeypair.publicKey,
        collection: collectionKeypair.publicKey,
        mplCoreProgram: MPL_CORE_PROGRAM_ID,
        systemProgram: SystemProgram.programId,
      })
      .rpc();

    assert.equal(await getCollectionTotalStaked(), "1", "total_staked should be '1' after staking burn NFT");

    // 3. Time travel past freeze period so burn_staked_nft can succeed
    const slot = await provider.connection.getSlot();
    const onChainTime = await provider.connection.getBlockTime(slot);
    const targetTimestamp = (onChainTime! + (TIME_TRAVEL_IN_DAYS + 1) * 86400) * 1000;
    await advanceTime({ absoluteTimestamp: targetTimestamp });

    const userRewardsAta = getAssociatedTokenAddressSync(
      rewardsMint,
      provider.wallet.publicKey,
      false,
      TOKEN_PROGRAM_ID,
      ASSOCIATED_TOKEN_PROGRAM_ID
    );
    const balanceBefore =
      (await provider.connection.getTokenAccountBalance(userRewardsAta)).value.uiAmount ?? 0;

    // 4. Burn the staked NFT
    const tx = await program.methods
      .burnStakedNft()
      .accountsPartial({
        owner: provider.wallet.publicKey,
        config,
        asset: burnNftKeypair.publicKey,
        collection: collectionKeypair.publicKey,
        updateAuthority,
        rewardsMint,
        userRewardsAta,
        tokenProgram: TOKEN_PROGRAM_ID,
        associatedTokenProgram: ASSOCIATED_TOKEN_PROGRAM_ID,
        systemProgram: SystemProgram.programId,
        mplCoreProgram: MPL_CORE_PROGRAM_ID,
      })
      .rpc();

    console.log("\nBurn staked NFT tx signature", tx);

    const balanceAfter =
      (await provider.connection.getTokenAccountBalance(userRewardsAta)).value.uiAmount ?? 0;
    console.log("Balance before burn:", balanceBefore);
    console.log("Balance after burn: ", balanceAfter);
    assert.isAbove(balanceAfter, balanceBefore, "Rewards should increase after burning staked NFT");

    const totalStakedAfterBurn = await getCollectionTotalStaked();
    console.log("Collection total_staked after burn:", totalStakedAfterBurn);
    assert.equal(totalStakedAfterBurn, "0", "total_staked should be '0' after burning staked NFT");

    const burnedAssetInfo = await provider.connection.getAccountInfo(burnNftKeypair.publicKey);
    assert.isTrue(
      burnedAssetInfo === null || (burnedAssetInfo.data.length === 1 && burnedAssetInfo.data[0] === 0),
      "Burned NFT account should be closed or truncated to Key::Uninitialized (1 zero byte)"
    );
  });
});
