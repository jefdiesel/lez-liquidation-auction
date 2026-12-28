# One auction on the public testnet

On 28 December 2026 the four programs were deployed to the public Logos testnet (`https://testnet.lez.logos.co`), made immutable, and used for one whole auction. It took 51 transactions in blocks 33380 to 33452, 75,616,182 units in fees and 92 minutes. None reverted.

What this does not show: every account was ours, the borrowers and both bidders included, and we set the price ourselves. All transactions were public, so there are no private bids here. The tokens have no value and are not Logos's. The settings are test values.

## The auction

| Step | Block | Transaction |
|---|---|---|
| The loan is liquidated and its collateral seized | 33447 | `9c9d2aea5b98684084ec11e9a7c77a1f7ffcd3f0e0db78494f19c67027e8ea95` |
| Alice covers 400,000,000 of the debt | 33448 | `7ac78c36da441341d8c1d00e32e2afa1b595f229fb48d4095e61dd6263272b4b` |
| Bob covers the rest and gets his change back | 33450 | `bc0baf627e9d7b03087f5d40a2abbd36a01b08b157f51d6bc27b5b8e55e6b459` |
| The borrower claims what was not sold | 33452 | `b547bb0b4a60e14055b01d13d59f3eecc626927d5d3842c389f596256f925849` |

The borrower owed 1,000,005,273 stablecoins, 5,273 of them fees, against 1,500,000,100 units of collateral. The two bids cleared all of it. The collateral went to:

| Who | Units |
|---|---|
| Alice, first bidder | 513,013,212 |
| Bob, second bidder | 774,293,516 |
| Reward for the liquidation | 75,000,005 |
| Back to the borrower | 137,693,367 |
| **Total, the same as was seized** | **1,500,000,100** |

## Programs

All four run the official build of `0d62d80` and are immutable.

| Program | Address | ImageID |
|---|---|---|
| token | `5EMVU2thWBLdTaKnNDZLBgE7Sfs4xnxpkHMWrcMiDJSE` | `9949397c…` |
| twap_oracle | `BGEodgYeK6XQQT1fETKYnt3z4aFbVMPka1yDJsn7ou8R` | `3b5f98c9…` |
| stablecoin | `EXjGV9csv3m7HRDAHJranavBSDSYF81BpmrG8FCGZtEX` | `db21e00f…` |
| liquidation | `6yBK3JRxATvSmQfEqoiniEa1zPvEeLfTGX4cYZ9rRN6s` | `da09dbc9…` |

The full ImageIDs are in [DECISIONS.md](DECISIONS.md), section 9. To compare a program with your own build from `scripts/build-guests.sh`, with `spel` pointed at the testnet:

```sh
spel program-info 6yBK3JRxATvSmQfEqoiniEa1zPvEeLfTGX4cYZ9rRN6s --verify liquidation.bin --format json
```

Other accounts: auction `A8SMK3rdbqbFVifcuS7q223dxwcNEm3eWaTnKxPicDX4`, liquidation settings `8WsskfW5DNYEwPoxjDaCKD3eDZNYpoxGsjPMi7WWjgw6`, stablecoin settings `4mM21EEfo24HKvtgHPGhRSgq6kE4r356K55BqmBnmmpv`, price feed `7Ppdiikdrrcd9bbB5yBS71jMCLkd133KT7FyjrJHyMwU`.

## Check a transaction

```sh
curl -s https://testnet.lez.logos.co -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getTransactionReceipt","params":["9c9d2aea5b98684084ec11e9a7c77a1f7ffcd3f0e0db78494f19c67027e8ea95"]}'
```

`getTransaction` with the same parameter gives the transaction and its block. A testnet reset would remove all of this.

## Settings

| Setting | Value |
|---|---|
| Price | 1.25 collateral per stablecoin, fixed |
| Borrowing / liquidation ratio | 150 % / 149.9994 % |
| Stability fee | the program's maximum, about 100 % a year, so the loan turns unhealthy in minutes |
| Discount | from 2 % to 10 %, 0.005 % a second |
| Reward | 5 % of the seized collateral |
| Oldest price a liquidation accepts | 1 hour |

## Every transaction

| Step | Block | Fee | Transaction |
|---|---|---|---|
| `deploy-token-segment-2` | 33380 | 239,240 | `dd88937c906cbe5ccaf8787c70eea17f6b79a9cdf18bf94bee03e1eaaf4968be` |
| `deploy-token-segment-1` | 33382 | 1,025,712 | `89a7b7a8bda653074bf592c92a07400df10524d3d855eb3e24c319028bbc04c5` |
| `deploy-token-segment-0` | 33384 | 1,578,960 | `7254dabe47d12dd8e27558efd97679fa49ac560bbb2e195aafa4bc37bbe5dc43` |
| `deploy-token-header` | 33385 | 1,812,720 | `ca47a42a83066e60383a4c378affd7d8e5020f329e69541c88a7697d35fc7118` |
| `deploy-twap_oracle-segment-3` | 33387 | 693,600 | `391f14bd0b7d59012ab3d443a74aaeb018d8caf09700598dfc2da1a93184005e` |
| `deploy-twap_oracle-segment-2` | 33388 | 1,480,336 | `1ccf2a1cac840e01e4a1ec52346035cac567b3239d188d2ded03cf16a7d89ea8` |
| `deploy-twap_oracle-segment-1` | 33389 | 1,578,960 | `a968927a23fe970576bdb380f99ded9523c3f4164708a10fac4a29ad485c380f` |
| `deploy-twap_oracle-segment-0` | 33390 | 1,578,960 | `7c0573de80f44089a27b29053a6d31cacf984f5034bd5c19d36844db23f4b4e4` |
| `deploy-twap_oracle-header` | 33391 | 3,054,080 | `9da569ea0de7eaa399b21e17a555d74637fb5829e68ad69b414990fc4f55fbeb` |
| `deploy-stablecoin-segment-4` | 33392 | 791,008 | `f3e3516b6bb2e08073094ba0bc0e1b7716f07d3a7bdf26e49f7d93a69367f7a0` |
| `deploy-stablecoin-segment-3` | 33393 | 1,577,744 | `65bcc6b1ef6198d1d8c9b0a97bfb98aadfea143f656342c69323e89dd83bd99c` |
| `deploy-stablecoin-segment-2` | 33394 | 1,677,302 | `6a68fde7d3508db6a56815786fc12348cd1017ea39dd0e3df762580aea024e21` |
| `deploy-stablecoin-segment-1` | 33395 | 1,578,960 | `7fbac19dd123a1a85facf62a346126129a9a4263e45f37da6bc072e49609f2b6` |
| `deploy-stablecoin-segment-0` | 33397 | 1,578,960 | `b6294ed48f756ef2ca4f695be79386c1eabb01040703e38eb02e314bd0c5555d` |
| `deploy-stablecoin-header` | 33398 | 3,938,224 | `f41f35f17b2426ce6fa54b835774f0d1779b433cf497b230f67c38136791408e` |
| `deploy-liquidation-segment-3` | 33401 | 580,608 | `f72da3436c729f729760586e1490b1e7ad646ded3ba77b8a03cd868f65e32e65` |
| `deploy-liquidation-segment-2` | 33402 | 1,367,344 | `b350bee88ae0a64ce5bdf93a4718411f0913733f1b4cbf3e7fbd778b08ac16e8` |
| `deploy-liquidation-segment-1` | 33404 | 1,578,960 | `154349dc53d9578fd9b69aacda0130ebf31bf0ccce4ce664c66e5e5e8a4d0f60` |
| `deploy-liquidation-segment-0` | 33405 | 1,578,960 | `26823a94cf66302aa37a566948ac513916327189afc7fbea2063527c2667f5d1` |
| `deploy-liquidation-header` | 33407 | 2,941,088 | `012495112dcae1f2fc23114f7c1ccb11fb1ee9017ae012663f9edfa56a6c519b` |
| `collateral` | 33408 | 272,504 | `11e587f55d943f2e3e788b258d0c05e71d14635e0432f0796e30c9cccdd6db0e` |
| `feed-source` | 33409 | 370,440 | `30653d2a9ca91122fcbbb70b99a54c945906748b1ede671bd66adcb5cd4d2485` |
| `feed-window` | 33411 | 2,732,928 | `e3187751361fb624c1d9509cfd48ccfaf4623a23f0d545cf3262b9bbfa1a90f4` |
| `initialize-stablecoin` | 33413 | 1,435,640 | `d17d48a23f52bc450cf4859196a802e6354fc8f562f9d9c17cecbc9a8ae41e33` |
| `initialize-liquidation` | 33415 | 367,160 | `d7776cb7ef353442087adcea1b36e8f1311bf9df1cf7dd18948906d846ab187c` |
| `finalize-token` | 33418 | 1,812,984 | `ebaf1e46ffb8bc02a38ab9f74331faac157e34e01e0eb48b732fa718d1ba74b3` |
| `finalize-twap_oracle` | 33420 | 3,054,344 | `ef759951eef63bd601952e87c3d3b722a04f56ca00db8a0793931c7da7cd7b4d` |
| `finalize-stablecoin` | 33421 | 3,938,488 | `4855919d13df535b1347fd9613bb4b59bc54f7e3b86704c60aebdc888314db59` |
| `finalize-liquidation` | 33422 | 2,942,039 | `5863cbc742f3e8d3127a972383a549e1ce9b76725b406cef0651b4935e415101` |
| `configure-liquidation` | 33425 | 389,920 | `75bafde03a91b98380b1a8a54ca5d6d251e2f4790368ddb2088d930b6e6afa7e` |
| `holding-dan` | 33427 | 377,234 | `b0bab24ab6011c843e71383e5905b6a537673b1e6cebdb04534dcb5c12245134` |
| `holding-alice` | 33429 | 377,234 | `d9b4971cb9ed2174bfba6b2b5bd4a25acfb56b9f0c8abbe97ba8f2b93b39837a` |
| `holding-bob` | 33431 | 336,016 | `7bcc3e808f402fd0f5f316917ce115fd51fc597c7586e3ddc196f33759906d67` |
| `holding-reward` | 33432 | 336,016 | `a4f00f92a6a8456c1b569dd0bc7d8a58f1929123a10af20107e30167d93d9a20` |
| `holding-carol-stable` | 33433 | 342,240 | `0563f3316ec21c44d2f7cb8d35740038862c0f9f5bb8d475d6d09946de932a57` |
| `holding-dan-stable` | 33434 | 343,024 | `c410bbd562b969acdeea85627ed1136cb6ab6e5d96838d19f22ffa4c807fc33d` |
| `holding-alice-stable` | 33435 | 343,808 | `6d069e3a1ea26f943f76bd31a4cbad69a5b984871603968e576f2322b5abffd7` |
| `holding-bob-stable` | 33436 | 344,592 | `f0145ddeed401a335bd8eca665c7f80e107407c1d5bd551064f5d687861f6d7c` |
| `collateral-to-dan` | 33437 | 229,517 | `0c80ca606bb706d86d54ebad2c8d1a9d6d786386256c9684b6e1179aef8ad46f` |
| `carol-opens` | 33438 | 1,326,494 | `12c11b0ba77ab504e0d75f654d7d2078dc3757d847f7a4a34a8fa4b1c6635ecb` |
| `carol-borrows` | 33439 | 1,710,710 | `b3831522a50fd7d78718cb419767febec87776b579434e3fa6cea973e8dcee3e` |
| `stablecoin-to-alice` | 33440 | 228,742 | `0a339fcbbcc6622104b1de246b06f08004e814dfe7960d778548ea9c5aa1d9af` |
| `stablecoin-to-bob` | 33441 | 229,509 | `850d534bf8a3a5ee0e9ab0257c68ea3e520bdc6e8f096f3587dac5123641cc19` |
| `dan-opens` | 33442 | 1,327,456 | `50f3380290e6c4edf92202971585bfb4d3ac934a39239d14e0fb0fc963f748a3` |
| `dan-borrows` | 33443 | 1,931,119 | `3793ec3df7a002d969153e7c1049b84ac061fe82eab92b3641ab13ecf68ca86c` |
| `record-price-0` | 33444 | 4,437,826 | `b1cb0fa566333dc8bd3e88ee528036a2d804cbffa8e5a3c03d302f439b24c37f` |
| `publish-price-0` | 33445 | 2,990,948 | `50a8bd0dc96d4894fdb9aeb4c76824a405bc95320030c6a3fb176d2886ea0f33` |
| `liquidate` | 33447 | 5,042,025 | `9c9d2aea5b98684084ec11e9a7c77a1f7ffcd3f0e0db78494f19c67027e8ea95` |
| `bid-alice-partial` | 33448 | 1,583,271 | `7ac78c36da441341d8c1d00e32e2afa1b595f229fb48d4095e61dd6263272b4b` |
| `bid-bob-rest` | 33450 | 1,658,649 | `bc0baf627e9d7b03087f5d40a2abbd36a01b08b157f51d6bc27b5b8e55e6b459` |
| `claim-dan` | 33452 | 571,579 | `b547bb0b4a60e14055b01d13d59f3eecc626927d5d3842c389f596256f925849` |
