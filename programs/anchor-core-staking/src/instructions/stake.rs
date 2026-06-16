use crate::error::ErrorCode;
use crate::state::Config;
use anchor_lang::prelude::*;
use mpl_core::{
    accounts::{BaseAssetV1, BaseCollectionV1},
    fetch_plugin,
    instructions::{
        AddCollectionPluginV1CpiBuilder, AddPluginV1CpiBuilder, UpdateCollectionPluginV1CpiBuilder,
        UpdatePluginV1CpiBuilder,
    },
    types::{
        Attribute, Attributes, FreezeDelegate, Plugin, PluginAuthority, PluginType, UpdateAuthority,
    },
    ID as MPL_CORE_ID,
};

#[derive(Accounts)]
pub struct Stake<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,
    #[account(
        seeds = [b"config", collection.key().as_ref()],
        bump = config.bump,
    )]
    pub config: Account<'info, Config>,
    #[account(
        mut,
        has_one = owner @ ErrorCode::InvalidOwner,
        constraint = asset.update_authority == UpdateAuthority::Collection(collection.key()) @ ErrorCode::InvalidUpdateAuthority,
    )]
    pub asset: Account<'info, BaseAssetV1>,
    #[account(
        mut,
        has_one = update_authority @ ErrorCode::InvalidUpdateAuthority,
    )]
    pub collection: Account<'info, BaseCollectionV1>,
    /// CHECK: This account is not initialized and is being used for signing purposes only
    #[account(
        seeds = [b"update_authority", collection.key().as_ref()],
        bump,
    )]
    pub update_authority: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
    /// CHECK: This is the ID of the MPL Core Program
    #[account(address = MPL_CORE_ID)]
    pub mpl_core_program: UncheckedAccount<'info>,
}

pub fn handler(ctx: Context<Stake>) -> Result<()> {
    // ── 1. Fetch existing asset attributes ───────────────────────────────
    let attributes_fetched: Option<Attributes> = fetch_plugin::<BaseAssetV1, Attributes>(
        &ctx.accounts.asset.to_account_info(),
        PluginType::Attributes,
    )
    .ok()
    .map(|(_, attrs, _)| attrs);

    // ── 2. Build asset attribute list ────────────────────────────────────
    let mut attributes_list: Vec<Attribute> = Vec::new();

    if let Some(attributes) = &attributes_fetched {
        for attribute in &attributes.attribute_list {
            if attribute.key == "staked" {
                require!(attribute.value == "false", ErrorCode::AlreadyStaked);
            } else if attribute.key != "staked_at" && attribute.key != "last_claimed_at" {
                // Preserve all other attributes, drop old staking timestamps
                attributes_list.push(attribute.clone());
            }
        }
    }

    let staked_at = Clock::get()?.unix_timestamp;

    attributes_list.push(Attribute {
        key: "staked".to_string(),
        value: "true".to_string(),
    });
    attributes_list.push(Attribute {
        key: "staked_at".to_string(),
        value: staked_at.to_string(),
    });
    // Initialize last_claimed_at to staked_at so reward calculation
    // is consistent whether or not the user ever calls claim_rewards
    attributes_list.push(Attribute {
        key: "last_claimed_at".to_string(),
        value: staked_at.to_string(),
    });

    // ── 3. Signing seeds ─────────────────────────────────────────────────
    let collection_key = ctx.accounts.collection.key();
    let signer_seeds = &[
        b"update_authority",
        collection_key.as_ref(),
        &[ctx.bumps.update_authority],
    ];

    // ── 4. Add or update asset Attributes plugin ─────────────────────────
    if attributes_fetched.is_none() {
        AddPluginV1CpiBuilder::new(&ctx.accounts.mpl_core_program.to_account_info())
            .asset(&ctx.accounts.asset.to_account_info())
            .collection(Some(&ctx.accounts.collection.to_account_info()))
            .payer(&ctx.accounts.owner.to_account_info())
            .authority(Some(&ctx.accounts.update_authority.to_account_info()))
            .system_program(&ctx.accounts.system_program.to_account_info())
            .plugin(Plugin::Attributes(Attributes {
                attribute_list: attributes_list,
            }))
            .init_authority(PluginAuthority::UpdateAuthority)
            .invoke_signed(&[signer_seeds])?;
    } else {
        UpdatePluginV1CpiBuilder::new(&ctx.accounts.mpl_core_program.to_account_info())
            .asset(&ctx.accounts.asset.to_account_info())
            .collection(Some(&ctx.accounts.collection.to_account_info()))
            .payer(&ctx.accounts.owner.to_account_info())
            .authority(Some(&ctx.accounts.update_authority.to_account_info()))
            .system_program(&ctx.accounts.system_program.to_account_info())
            .plugin(Plugin::Attributes(Attributes {
                attribute_list: attributes_list,
            }))
            .invoke_signed(&[signer_seeds])?;
    }

    // ── 5. Freeze the asset via FreezeDelegate plugin ────────────────────
    AddPluginV1CpiBuilder::new(&ctx.accounts.mpl_core_program.to_account_info())
        .asset(&ctx.accounts.asset.to_account_info())
        .collection(Some(&ctx.accounts.collection.to_account_info()))
        .payer(&ctx.accounts.owner.to_account_info())
        .authority(Some(&ctx.accounts.owner.to_account_info()))
        .system_program(&ctx.accounts.system_program.to_account_info())
        .plugin(Plugin::FreezeDelegate(FreezeDelegate { frozen: true }))
        .init_authority(PluginAuthority::UpdateAuthority)
        .invoke()?;

    // ── 6. Fetch collection Attributes plugin ────────────────────────────
    let collection_attrs_fetched: Option<Attributes> =
        fetch_plugin::<BaseCollectionV1, Attributes>(
            &ctx.accounts.collection.to_account_info(),
            PluginType::Attributes,
        )
        .ok()
        .map(|(_, attrs, _)| attrs);

    // ── 7. Update OR initialize collection total_staked ──────────────────
    match collection_attrs_fetched {
        // Collection already has Attributes plugin — update total_staked
        Some(collection_attrs) => {
            let mut new_collection_list: Vec<Attribute> =
                Vec::with_capacity(collection_attrs.attribute_list.len());
            let mut found = false;

            for attr in &collection_attrs.attribute_list {
                if attr.key == "total_staked" {
                    found = true;
                    let current = attr
                        .value
                        .parse::<u64>()
                        .map_err(|_| ErrorCode::InvalidTimestamp)?;
                    let updated = current.checked_add(1).ok_or(ErrorCode::InvalidRewardsBps)?;
                    new_collection_list.push(Attribute {
                        key: attr.key.clone(),
                        value: updated.to_string(),
                    });
                } else {
                    new_collection_list.push(attr.clone());
                }
            }

            // Edge case: Attributes plugin exists but total_staked key is missing
            if !found {
                new_collection_list.push(Attribute {
                    key: "total_staked".to_string(),
                    value: "1".to_string(),
                });
            }

            UpdateCollectionPluginV1CpiBuilder::new(
                &ctx.accounts.mpl_core_program.to_account_info(),
            )
            .collection(&ctx.accounts.collection.to_account_info())
            .authority(Some(&ctx.accounts.update_authority.to_account_info()))
            .payer(&ctx.accounts.owner.to_account_info())
            .system_program(&ctx.accounts.system_program.to_account_info())
            .plugin(Plugin::Attributes(Attributes {
                attribute_list: new_collection_list,
            }))
            .invoke_signed(&[signer_seeds])?;
        }

        // Collection has no Attributes plugin yet — add it with total_staked = 1
        None => {
            AddCollectionPluginV1CpiBuilder::new(&ctx.accounts.mpl_core_program.to_account_info())
                .collection(&ctx.accounts.collection.to_account_info())
                .authority(Some(&ctx.accounts.update_authority.to_account_info()))
                .payer(&ctx.accounts.owner.to_account_info())
                .system_program(&ctx.accounts.system_program.to_account_info())
                .plugin(Plugin::Attributes(Attributes {
                    attribute_list: vec![Attribute {
                        key: "total_staked".to_string(),
                        value: "1".to_string(),
                    }],
                }))
                .init_authority(PluginAuthority::UpdateAuthority)
                .invoke_signed(&[signer_seeds])?;
        }
    }

    Ok(())
}
