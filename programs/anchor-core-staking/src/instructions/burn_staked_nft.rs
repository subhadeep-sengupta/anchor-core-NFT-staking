use crate::error::ErrorCode;
use crate::Config;
use anchor_lang::prelude::*;
use anchor_spl::{
    associated_token::AssociatedToken,
    token_interface::{mint_to_checked, Mint, MintToChecked, TokenAccount, TokenInterface},
};
use mpl_core::{
    accounts::{BaseAssetV1, BaseCollectionV1},
    fetch_asset_plugin, fetch_plugin,
    instructions::{
        BurnV1, BurnV1CpiBuilder, UpdateCollectionPluginV1CpiBuilder, UpdatePluginV1CpiBuilder,
    },
    types::{Attribute, Attributes, FreezeDelegate, Plugin, PluginType, UpdateAuthority},
    ID as MPL_CORE_ID,
};

const SECONDS_PER_DAY: i64 = 86400;

#[derive(Accounts)]
pub struct BurnStakedNft<'info> {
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
        has_one = update_authority @ ErrorCode::InvalidUpdateAuthority
    )]
    pub collection: Account<'info, BaseCollectionV1>,
    /// CHECK: This account data is not used, we only verify the address
    #[account(
        seeds = [b"update_authority", collection.key().as_ref()],
        bump,
    )]
    pub update_authority: UncheckedAccount<'info>,
    #[account(
        mut,
        seeds = [b"rewards_mint", config.key().as_ref()],
        bump = config.rewards_bump,
    )]
    pub rewards_mint: InterfaceAccount<'info, Mint>,
    #[account(
        init_if_needed,
        payer = owner,
        associated_token::mint = rewards_mint,
        associated_token::authority = owner,
    )]
    pub user_rewards_ata: InterfaceAccount<'info, TokenAccount>,
    pub token_program: Interface<'info, TokenInterface>,
    pub associated_token_program: Program<'info, AssociatedToken>,
    pub system_program: Program<'info, System>,
    /// CHECK: This is the MPL Core program
    #[account(address = Pubkey::from(MPL_CORE_ID.to_bytes()))]
    pub mpl_core_program: UncheckedAccount<'info>,
}

impl<'info> BurnStakedNft<'info> {
    pub fn burn_staked_nft(&mut self, bumps: BurnStakedNftBumps) -> Result<()> {
        let attributes_fetched: Option<Attributes> =
            fetch_asset_plugin(&self.asset.to_account_info(), PluginType::Attributes)
                .ok()
                .map(|(_, attrs, _)| attrs);

        require!(attributes_fetched.is_some(), ErrorCode::AssetNotStaked);

        let attributes = attributes_fetched.unwrap();

        let current_timestamp = Clock::get()?.unix_timestamp;

        let mut staked_at: i64 = 0;
        let mut last_claimed_at: i64 = 0;
        let mut has_last_claimed = false;

        for attribute in &attributes.attribute_list {
            match attribute.key.as_str() {
                "staked" => {
                    require!(attribute.value == "true", ErrorCode::AssetNotStaked);
                }
                "staked_at" => {
                    staked_at = attribute
                        .value
                        .parse::<i64>()
                        .map_err(|_| ErrorCode::InvalidTimestamp)?;
                }
                "last_claimed_at" => {
                    last_claimed_at = attribute
                        .value
                        .parse::<i64>()
                        .map_err(|_| ErrorCode::InvalidTimestamp)?;
                    has_last_claimed = true;
                }
                _ => {}
            }
        }

        let total_staked_time = current_timestamp
            .checked_sub(staked_at)
            .ok_or(ErrorCode::InvalidTimestamp)?
            .checked_div(SECONDS_PER_DAY)
            .ok_or(ErrorCode::InvalidTimestamp)?;

        require!(
            total_staked_time > self.config.freeze_period as i64,
            ErrorCode::FreezePeriodNotElapsed
        );

        if !has_last_claimed {
            last_claimed_at = staked_at; // backward compat for legacy NFTs
        }

        let reward_days = current_timestamp
            .checked_sub(last_claimed_at)
            .ok_or(ErrorCode::InvalidTimestamp)?
            .checked_div(SECONDS_PER_DAY)
            .ok_or(ErrorCode::InvalidTimestamp)?;

        let attributes_list = vec![
            Attribute {
                key: "staked".to_string(),
                value: "false".to_string(),
            },
            Attribute {
                key: "staked_at".to_string(),
                value: "0".to_string(),
            },
            Attribute {
                key: "last_claimed_at".to_string(),
                value: "0".to_string(),
            },
        ];

        let collection_key = self.collection.key();
        let signer_seeds = &[
            b"update_authority",
            collection_key.as_ref(),
            &[bumps.update_authority],
        ];

        let amount = (reward_days as u64)
            .checked_mul(self.config.rewards_bps as u64)
            .ok_or(ErrorCode::InvalidRewardsBps)?
            .checked_mul(10u64.pow(self.rewards_mint.decimals as u32))
            .ok_or(ErrorCode::InvalidRewardsBps)?
            .checked_div(10000u64)
            .ok_or(ErrorCode::InvalidRewardsBps)?;

        let config_seeds = &[b"config", collection_key.as_ref(), &[self.config.bump]];
        let config_signer_seeds = &[&config_seeds[..]];

        mint_to_checked(
            CpiContext::new_with_signer(
                self.token_program.to_account_info(),
                MintToChecked {
                    mint: self.rewards_mint.to_account_info(),
                    to: self.user_rewards_ata.to_account_info(),
                    authority: self.config.to_account_info(),
                },
                config_signer_seeds,
            ),
            amount,
            self.rewards_mint.decimals,
        )?;

        // ── 8. Decrement collection total_staked ─────────────────────────────
        let collection_attrs_fetched: Option<Attributes> =
            fetch_plugin::<BaseCollectionV1, Attributes>(
                &self.collection.to_account_info(),
                PluginType::Attributes,
            )
            .ok()
            .map(|(_, attrs, _)| attrs);

        // Only update if the collection has the Attributes plugin
        // (guards against collections initialized before this feature was added)
        if let Some(collection_attrs) = collection_attrs_fetched {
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
                    // checked_sub prevents underflow if total_staked is already 0
                    let updated = current.saturating_sub(1);
                    new_collection_list.push(Attribute {
                        key: attr.key.clone(),
                        value: updated.to_string(),
                    });
                } else {
                    new_collection_list.push(attr.clone());
                }
            }

            // Edge case: plugin exists but total_staked key is absent
            if !found {
                new_collection_list.push(Attribute {
                    key: "total_staked".to_string(),
                    value: "0".to_string(),
                });
            }

            UpdateCollectionPluginV1CpiBuilder::new(&self.mpl_core_program.to_account_info())
                .collection(&self.collection.to_account_info())
                .authority(Some(&self.update_authority.to_account_info()))
                .payer(&self.owner.to_account_info())
                .system_program(&self.system_program.to_account_info())
                .plugin(Plugin::Attributes(Attributes {
                    attribute_list: new_collection_list,
                }))
                .invoke_signed(&[signer_seeds])?;
        }

        UpdatePluginV1CpiBuilder::new(&self.mpl_core_program.to_account_info())
            .asset(&self.asset.to_account_info())
            .collection(Some(&self.collection.to_account_info()))
            .payer(&self.owner.to_account_info())
            .authority(Some(&self.update_authority.to_account_info()))
            .system_program(&self.system_program.to_account_info())
            .plugin(Plugin::FreezeDelegate(FreezeDelegate { frozen: false }))
            .invoke_signed(&[signer_seeds])?;

        BurnV1CpiBuilder::new(&self.mpl_core_program.to_account_info())
            .asset(&self.asset.to_account_info())
            .collection(Some(&self.collection.to_account_info()))
            .payer(&self.owner.to_account_info())
            .authority(Some(&self.owner.to_account_info()))
            .system_program(Some(&self.system_program.to_account_info()))
            .invoke()?;
        Ok(())
    }
}
