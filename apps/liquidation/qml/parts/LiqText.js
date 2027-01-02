.pragma library

// Text and drawing only. Every amount, price and time arrives as a decimal string. What is
// sent goes back as the same string; numbers are made of it only for a bar or an estimate.

function clean(value) {
    return String(value === undefined || value === null ? "" : value)
}

// What a person may type as a whole number: "1234567", or "1,234,567" with one kind of
// separator between groups of three. Anything else is empty: "1,5" is not 15, and
// "1.234" could be a decimal.
function digitsOf(typed) {
    var text = clean(typed).trim()
    if (!/^[0-9]+$/.test(text)) {
        if (!/^[1-9][0-9]{0,2}([,_' \u00a0\u202f][0-9]{3})+$/.test(text))
            return ""
        var separators = text.replace(/[0-9]/g, "")
        if (separators.split(separators[0]).join("") !== "")
            return ""
        text = text.replace(/[^0-9]/g, "")
    }
    return text.replace(/^0+(?=[0-9])/, "")
}

function isZero(value) {
    return /^0*$/.test(clean(value))
}

// Whether the whole number a is larger than b.
function isLarger(a, b) {
    var x = clean(a).replace(/^0+/, ""), y = clean(b).replace(/^0+/, "")
    return x.length !== y.length ? x.length > y.length : x > y
}

function smaller(a, b) {
    return isLarger(a, b) ? b : a
}

function group(value) {
    var text = clean(value)
    var dot = text.indexOf(".")
    var whole = dot < 0 ? text : text.slice(0, dot)
    return whole.replace(/\B(?=(\d{3})+(?!\d))/g, ",") + (dot < 0 ? "" : text.slice(dot))
}

var SUPERSCRIPT = ["⁰", "¹", "²", "³", "⁴", "⁵", "⁶", "⁷", "⁸", "⁹"]

// Up to 24 digits in full: amounts beside each other must be easy to compare. Longer ones are
// cut to four digits, 1.234 × 10²⁵, and the whole value is one copy away.
function amount(value) {
    var text = clean(value)
    if (text === "")
        return "–"
    if (!/^[0-9]{25,}$/.test(text))
        return group(text)
    var power = String(text.length - 1).split("").map(function(d) { return SUPERSCRIPT[Number(d)] })
    return text[0] + "." + text.slice(1, 4) + " × 10" + power.join("")
}

// "+5" or "-5" as an amount with its sign.
function signed(value) {
    var text = clean(value)
    return text[0] === "+" ? "+" + amount(text.slice(1)) : text[0] === "-" ? "−" + amount(text.slice(1)) : amount(text)
}

// The same text, which may go on to the next line after a separator.
function breakable(text) {
    return clean(text).replace(/,(?=[0-9])/g, ",\u200b")
}

function shortId(id) {
    var text = clean(id)
    return text.length > 13 ? text.slice(0, 6) + "…" + text.slice(-4) : text
}

// ---- prices, ratios and discounts: 27 decimals -----------------------------------------------

function fraction(value) {
    return clean(value) === "" ? NaN : Number(value) / 1e27
}

function percentOf(part) {
    if (isNaN(part))
        return "–"
    var percent = part * 100
    if (percent >= 100000)
        return qsTr("over 100,000%")
    return group(percent >= 1000 ? percent.toFixed(0) : percent.toFixed(2).replace(/\.?0+$/, "")) + "%"
}

function percent(value) {
    return percentOf(fraction(value))
}

function price(part) {
    if (isNaN(part))
        return "–"
    if (part === 0)
        return "0"
    // Beyond that it is a number of units nobody reads as a price.
    if (part >= 1e15 || part < 1e-9)
        return part.toExponential(3)
    var digits = Math.max(0, Math.min(12, 5 - Math.floor(Math.log(part) / Math.LN10)))
    var text = part.toFixed(digits)
    return group(digits === 0 ? text : text.replace(/\.?0+$/, ""))
}

// ---- time --------------------------------------------------------------------------------------

function duration(milliseconds) {
    var seconds = Math.max(0, Math.round(Number(milliseconds) / 1000))
    if (seconds < 90)
        return seconds === 1 ? qsTr("1 second") : qsTr("%1 seconds").arg(seconds)
    var minutes = Math.round(seconds / 60)
    if (minutes < 90)
        return qsTr("%1 minutes").arg(minutes)
    var hours = Math.round(minutes / 60)
    return hours < 48 ? qsTr("%1 hours").arg(hours) : qsTr("%1 days").arg(group(String(Math.round(hours / 24))))
}

// How old the collateral's price is, by the chain's clock or this device's, whichever is ahead:
// the chain's stands still while no blocks come.
function priceAge(overview, now) {
    var price = overview.deployment && overview.deployment.price
    return price ? Math.max(Number(overview.chainTime), now) - Number(price.timestamp) : 0
}

function priceIsOver(overview, now) {
    return priceAge(overview, now) > Number((overview.deployment || {}).maximumPriceAgeMilliseconds)
}

// ---- a loan ------------------------------------------------------------------------------------

// How far above the line, in billionths of it, as a share: 0.05 is 5% above.
function distance(loan) {
    var health = clean(loan && loan.health)
    return health === "" ? NaN : Number(health) / 1e9 - 1
}

function standing(loan) {
    var above = distance(loan)
    if (isNaN(above))
        return qsTr("No ratio to compare")
    // At the line itself a loan can't be liquidated. Closer than the two digits show, it has no number.
    if (above !== 0 && Math.abs(above) < 0.00005)
        return above < 0 ? qsTr("Just below the line") : qsTr("Just above the line")
    if (above < 0)
        return qsTr("%1 below the line").arg(percentOf(-above))
    return above > 10 ? qsTr("Far above the line") : qsTr("%1 above the line").arg(percentOf(above))
}

// "below", "close" (within 5%), "above" or "".
function risk(loan) {
    var above = distance(loan)
    return isNaN(above) ? "" : above < 0 ? "below" : above < 0.05 ? "close" : "above"
}

// ---- an auction --------------------------------------------------------------------------------

// The discount after `passed` milliseconds more of the chain's time.
function discountAfter(auction, passed) {
    var now = fraction(auction.discount) + Math.max(0, passed) * fraction(auction.discountPerMillisecond)
    return Math.min(now, fraction(auction.maximumDiscount))
}

function share(left, whole) {
    var all = Number(clean(whole))
    return all > 0 ? Math.max(0, Math.min(1, Number(clean(left)) / all)) : 0
}

function auctionStatus(auction) {
    switch (clean(auction.status)) {
    case "open": return qsTr("Open")
    case "claimable": return qsTr("Ended, collateral left to claim")
    case "finished": return qsTr("Finished")
    // Of surplus and of debt.
    case "sold": return qsTr("Sold out")
    case "covered": return qsTr("All of the debt is covered")
    case "closed": return qsTr("Closed before all of it was taken")
    default: return ""
    }
}

// ---- the three kinds of auction ----------------------------------------------------------------

// What a bid at an auction of this kind pays and gets, and the words of the bid panel. The names
// of the tokens are those of the backend's lists.
function sale(kind) {
    switch (clean(kind)) {
    case "surplus": return {
        pays: "protocolTokens", gets: "stablecoins",
        intro: qsTr("Pay protocol tokens and get stablecoins, in one transaction. The protocol tokens are burned: nobody gets them. You can buy a part. What the auction doesn't need comes back."),
        pay: qsTr("Protocol tokens to pay"),
        sendTo: qsTr("Send the stablecoins to"),
        minimum: qsTr("At least this many stablecoins"),
        rival: qsTr("If someone bids first, for this many protocol tokens"),
        then: qsTr("Then you get %1 stablecoins, pay %2 and %3 come back."),
        noPayer: qsTr("This wallet has no account that holds this stablecoin's protocol token, so there is nothing to bid with."),
        noReceiver: qsTr("This wallet has no account that holds this stablecoin, so there is nowhere to send what you buy. Create one with the Token app, then come back."),
        noChange: qsTr("What a private bid has left goes to a public account that holds the protocol token, and this wallet has none. Create one with the Token app, then come back."),
        meanwhile: qsTr("The auction goes on meanwhile. The price only falls, so your protocol tokens buy as much or more. But others can bid first: then you get what is left, and the rest comes back. If nothing is left, your protocol tokens stay where they are, and the network fee is gone."),
        seen: qsTr("Everyone can see this auction, how much was bid, and the public accounts that get the stablecoins and the change.")
    }
    case "debt": return {
        pays: "stablecoins", gets: "protocolTokens",
        intro: qsTr("Pay stablecoins and get new protocol tokens, in one transaction. The stablecoins are burned to cover the debt, and the protocol tokens are minted for you. You can take a part. What the auction doesn't need comes back."),
        pay: qsTr("Stablecoins to pay"),
        sendTo: qsTr("Send the protocol tokens to"),
        minimum: qsTr("At least this many protocol tokens"),
        rival: qsTr("If someone bids first, for this many stablecoins"),
        then: qsTr("Then you get %1 protocol tokens, pay %2 and %3 come back."),
        noPayer: qsTr("This wallet has no account that holds this stablecoin, so there is nothing to bid with."),
        noReceiver: qsTr("This wallet has no account that holds the protocol token, so there is nowhere to send what you buy. Create one with the Token app, then come back."),
        noChange: qsTr("What a private bid has left goes to a public account that holds this stablecoin, and this wallet has none. Create one with the Token app, then come back."),
        meanwhile: qsTr("The auction goes on meanwhile. It only gives more for a stablecoin with time, so yours buy as much or more. But others can bid first: then you get what is left, and the rest comes back. If nothing is left, your stablecoins stay where they are, and the network fee is gone."),
        seen: qsTr("Everyone can see this auction, how much was bid, and the public accounts that get the protocol tokens and the change.")
    }
    default: return {
        pays: "stablecoins", gets: "collateral",
        intro: qsTr("Pay stablecoins and get collateral at the discount, in one transaction. You can buy a part. What the auction doesn't need comes back."),
        pay: qsTr("Stablecoins to pay"),
        sendTo: qsTr("Send the collateral to"),
        minimum: qsTr("At least this much collateral"),
        rival: qsTr("If someone bids first, for this many stablecoins"),
        then: qsTr("Then you get %1 collateral, pay %2 and %3 come back."),
        noPayer: qsTr("This wallet has no account that holds this stablecoin, so there is nothing to bid with."),
        noReceiver: qsTr("This wallet has no account that holds the collateral token, so there is nowhere to send what you buy. Create one with the Token app, then come back."),
        noChange: qsTr("What a private bid has left goes to a public account that holds this stablecoin, and this wallet has none. Create one with the Token app, then come back."),
        meanwhile: qsTr("The auction goes on meanwhile. The price only falls, so your stablecoins buy as much or more. But others can bid first: then you get what is left, and the rest comes back. If nothing is left, your stablecoins stay where they are, and the network fee is gone."),
        seen: qsTr("Everyone can see this auction, how much was bid, and the public accounts that get the collateral and the change.")
    }
    }
}

// The wallet's public accounts for a token of sale().
function holdings(backend, token) {
    if (!backend)
        return []
    return Array.from((token === "stablecoins" ? backend.stablecoinHoldings
        : token === "protocolTokens" ? backend.protocolTokenHoldings : backend.collateralHoldings) || [])
}

// When the next step of a surplus or debt auction counts, and what it changes. Only blocks count
// the time, and a block prices a bid at the time of the one before it.
function nextStep(auction, now) {
    if (clean(auction.nextPrice) === "")
        return auction.kind === "debt" ? qsTr("That is the most this auction gives.") : qsTr("That is the lowest price of this auction.")
    var next = price(fraction(auction.nextPrice)), left = Number(auction.nextPriceAt) - now
    return auction.kind === "debt"
        ? (left > 0 ? qsTr("In about %1 it gives more: %2.").arg(duration(left)).arg(next) : qsTr("One of the next blocks gives more: %1.").arg(next))
        : (left > 0 ? qsTr("In about %1 it gets cheaper: %2.").arg(duration(left)).arg(next) : qsTr("It gets cheaper with one of the next blocks: %1.").arg(next))
}

// What it is for, and what becomes of the tokens.
function systemAbout(kind) {
    return clean(kind) === "debt"
        ? qsTr("Covers bad debt. Bidders pay stablecoins, which are burned, and get protocol tokens that are newly minted for them. It starts with few tokens for a stablecoin and gives more with time.")
        : qsTr("Sells surplus stablecoins. Bidders pay protocol tokens, which are burned: nobody gets them. It starts at a high price, which falls with time.")
}

// Which surplus or debt auction, as a heading.
function systemTitle(kind) {
    return clean(kind) === "debt" ? qsTr("Debt auction") : qsTr("Surplus auction")
}

// ---- actions and refusals ---------------------------------------------------------------------

// `about` is the kind of auction, where there is one.
function actionTitle(kind, about) {
    switch (clean(kind)) {
    case "liquidate": return qsTr("Liquidate a loan")
    case "bid": return qsTr("Bid")
    case "claim": return qsTr("Claim collateral")
    case "prepare": return qsTr("Prepare a private account")
    case "move": return qsTr("Move tokens")
    case "settle": return qsTr("Settle bad debt")
    case "start": return clean(about) === "debt" ? qsTr("Start a debt auction") : clean(about) === "surplus" ? qsTr("Start a surplus auction") : qsTr("Start an auction")
    case "close": return clean(about) === "debt" ? qsTr("Close the debt auction") : clean(about) === "surplus" ? qsTr("Close the surplus auction") : qsTr("Close an auction")
    default: return ""
    }
}

function stepTitle(name, about) {
    switch (clean(name)) {
    case "liquidate": return qsTr("Liquidate the loan and open its auction")
    case "bid": return clean(about) === "surplus" ? qsTr("Burn the protocol tokens and take the stablecoins")
        : clean(about) === "debt" ? qsTr("Burn the stablecoins and take the new protocol tokens")
        : qsTr("Pay the stablecoins and take the collateral")
    case "settle": return qsTr("Burn surplus against the bad debt")
    case "start": return qsTr("Open the auction")
    case "close": return qsTr("Put back what nobody took")
    case "claim": return qsTr("Send the collateral to your account")
    case "prepare": return qsTr("Make the private account able to hold the token")
    case "move": return qsTr("Send the tokens")
    default: return clean(name)
    }
}

// While the wallet makes a proof.
function proving(seconds, kind) {
    return (Number(seconds) < 60 ? qsTr("Making a proof on this computer.")
            : qsTr("Making a proof on this computer, for %1 so far.").arg(duration(Number(seconds) * 1000)))
        + " " + qsTr("Nothing is sent yet. Keep Basecamp open: if you close it before the proof is done, nothing is sent.")
        + (kind === "bid" ? " " + qsTr("The auction goes on meanwhile.") : "")
        + " " + qsTr("The wallet can't do anything else until then.")
}

// While the wallet tries a transaction out and sends it.
function sending() {
    return qsTr("Your wallet tries it out first, then sends it. On a slow network that can take a few minutes. If you close the app meanwhile, it checks what became of it when you open it again, and won't send it again by itself.")
}

// What became of a transaction the user stopped waiting for.
function settledTitle(entry) {
    return entry.settled === "applied" ? qsTr("The transaction you stopped waiting for went through")
        : entry.settled === "reverted" ? qsTr("The transaction you stopped waiting for was refused")
        : entry.followed ? qsTr("One of your transactions went through")
        : qsTr("The transaction you stopped waiting for probably went through")
}
function settledText(entry) {
    return entry.settled === "applied" ? qsTr("The network has carried it out. If you do it again, it comes on top.")
        : entry.settled === "reverted" ? qsTr("It was in a block, but the program refused it. No tokens moved, and only the network fee is gone.")
        : (entry.followed ? qsTr("It was this one or one you sent after it, from the same account. The app can't tell which.")
            : qsTr("The account has moved on since. The app has no receipt for it."))
            + " " + qsTr("Compare your token balances and the auction before you do it again: it would come on top.")
}

// How long that takes, before it starts.
function proofTime() {
    return qsTr("Making the proof takes this computer several minutes, and a slow one much longer. It can use up to 10 GB of memory, so close what you don't need.")
}

// The same of what only the ledger and its two auctions refuse, or refuse for reasons of their own.
function systemReason(code, about) {
    var surplus = about === "surplus", debt = about === "debt"
    switch (code) {
    case "no_system_auctions":
        return qsTr("This stablecoin was set up before surplus and debt auctions existed. It has none, and can't get them.")
    case "no_protocol_token":
        return qsTr("This stablecoin was set up without a protocol token, so it has no surplus and no debt auctions.")
    case "no_bad_debt": return qsTr("There is no bad debt to settle.")
    case "no_surplus": return qsTr("There is no surplus to settle it with.")
    case "bad_debt_first": return qsTr("There is still bad debt. Surplus pays that first, and is sold only when none is left.")
    case "auction_open": return qsTr("One of these auctions is open already. The next one can start when it is over.")
    case "surplus_too_small": return qsTr("There isn't enough surplus yet. The protocol keeps a reserve and sells only what comes on top of it.")
    case "bad_debt_too_small": return qsTr("There isn't enough bad debt for an auction. Surplus pays it off over time.")
    case "auction_has_time": return qsTr("This auction still has time. It can be closed once its last price has stood for a while.")
    }
    if (!surplus && !debt)
        return ""
    switch (code) {
    case "liquidation_not_configured": return qsTr("The stablecoin doesn't take orders from this program.")
    case "protocol_frozen": return qsTr("The stablecoin is frozen, and no surplus auction can start until it is unfrozen. One that is open goes on.")
    case "auction_over": return qsTr("This auction is over. There is nothing left to take.")
    case "nothing_offered": return surplus ? qsTr("Enter how many protocol tokens to pay.") : qsTr("Enter how many stablecoins to pay.")
    case "buys_nothing": return surplus ? qsTr("That is too little to buy even one unit of the stablecoin. Pay more.") : qsTr("That is too little to get even one unit of the protocol token. Pay more.")
    case "below_minimum": return surplus ? qsTr("This would give fewer stablecoins than your \"at least\". Lower that, or wait: the price only falls.")
        : qsTr("This would give fewer protocol tokens than your \"at least\". Lower that, or wait: the auction only gives more.")
    case "invalid_bidder_holding": return surplus ? qsTr("You can't pay from that account. It must hold the protocol token.") : qsTr("You can't pay from that account. It must hold this stablecoin.")
    case "invalid_collateral_holding": return surplus ? qsTr("The stablecoins can't go to that account. It must hold this stablecoin, and not be the one that pays.") : qsTr("The protocol tokens can't go to that account. It must hold the protocol token, and not be the one that pays.")
    case "invalid_change_holding": return surplus ? qsTr("The change can't go to that account. It must hold the protocol token, and not be the one that gets the stablecoins.") : qsTr("The change can't go to that account. It must hold this stablecoin, and not be the one that gets the protocol tokens.")
    }
    return ""
}

// The accounts to choose from, private ones that can hold the token last.
function withPrivate(open, accounts, token) {
    var rows = Array.from(open || [])
    Array.from(accounts || []).forEach(function(account) {
        if (clean(account[token]) !== "")
            rows.push({ id: account.id, balance: account[token], hidden: true, native: account.native })
    })
    return rows
}

// The rule behind a code, in words. `about` is the kind of auction, where there is one.
function explain(code, reason, about) {
    var text = clean(code)
    if (text.indexOf("not_sent:") === 0)
        return qsTr("Nothing was sent, and it cost nothing.") + " " + explain(text.slice(9), reason, about)
    if (text.indexOf("not_taken:") === 0)
        return qsTr("The network's node had the signed transaction, and says that it didn't take it. To be sure, look at your accounts before you try again.")
            + " " + explain(text.slice(10), reason, about)
    var system = systemReason(text, clean(about))
    if (system !== "")
        return system
    switch (text) {
    case "": return ""
    // Every liquidation.
    case "liquidation_not_configured":
        return qsTr("The stablecoin doesn't take liquidations from this program.")
    case "protocol_frozen":
        return qsTr("The stablecoin is frozen, and no loan can be liquidated until it is unfrozen. Auctions that are open go on: bidding and claiming still work.")
    case "redemption_price_zero":
        return qsTr("The redemption price has fallen to zero, so no loan can be liquidated.")
    case "tokens_differ":
        return qsTr("The stablecoin and the liquidation program were set up for different tokens, so no loan can be liquidated.")
    case "price_unavailable":
        return qsTr("There is no price this app can read. No loan can be liquidated until the feed has one. Open auctions go on without it.")
    case "price_stale":
        return qsTr("The collateral's price is too old. No loan can be liquidated until the feed is updated. Open auctions go on without it.")
    case "price_in_future":
        return qsTr("The feed's price is dated in the future, so no loan can be liquidated until the chain's clock has passed it.")
    case "price_of_other_pair":
        return qsTr("The feed prices other tokens, so no loan can be liquidated.")
    case "price_out_of_range":
        return qsTr("The feed's price is zero or out of range, so no loan can be liquidated.")
    // This loan.
    case "position_not_found": return qsTr("There is no loan on this account any more.")
    case "position_healthy": return qsTr("This loan is not below the liquidation line, so it can't be liquidated now.")
    case "invalid_reward_holding": return qsTr("The reward can't go to that account. It must hold the collateral token.")
    // A bid.
    case "auction_over": return qsTr("This auction is over. There is nothing left to buy.")
    case "auction_not_found": return qsTr("The network doesn't show this auction. If it was opened just now, that can take a moment.")
    case "minimum_zero": return qsTr("With 0 as the least you accept, you could pay and get nothing when somebody else's bid lands first. Enter at least 1.")
    case "nothing_offered": return qsTr("Enter how many stablecoins to pay.")
    case "buys_nothing": return qsTr("That is too little to buy even one unit of collateral. Pay more.")
    case "below_minimum": return qsTr("This would give less collateral than your \"at least\". Lower that, or wait: the discount only grows.")
    case "insufficient_balance": return qsTr("The account you are paying from doesn't hold that much.")
    case "invalid_bidder_holding": return qsTr("You can't pay from that account. It must hold this stablecoin.")
    case "invalid_collateral_holding": return qsTr("The collateral can't go to that account. It must hold the collateral token.")
    case "invalid_change_holding": return qsTr("The change can't go to that account. It must hold this stablecoin, and not be the one that gets the collateral.")
    // A claim.
    case "auction_running": return qsTr("The auction is still running. What it doesn't need can be claimed when it is over.")
    case "nothing_to_claim": return qsTr("There is nothing left to claim here.")
    // The fee and the wallet.
    case "fee_payer_short":
        return qsTr("The account you chose to pay the network fee doesn't hold enough for it, or the fee went up after the app asked for it. The network sets aside more than the fee comes to, and gives the rest back. Add network tokens to that account. A private bid pays its own fee; for anything else you can choose another fee payer in the wallet menu. Press it there also when the menu already names it: the app doesn't pay from an account you didn't choose.")
    case "fee_payer_required":
        return qsTr("No public account in this wallet can pay the network fee. Fund one, then choose it as the fee payer in the wallet menu.")
    case "fee_payer_unread":
        return qsTr("The network didn't answer when the app asked for your balances, so it doesn't know yet which account can pay the network fee. It asks for them again by itself.")
    case "fee_payer_changed":
        return qsTr("Another account would pay the network fee now than when you pressed the button. Look at the numbers, then press it again.")
    case "wallet_unavailable": return qsTr("Connect your wallet first.")
    case "account_not_in_wallet": return qsTr("The account that has to sign this isn't in the open wallet.")
    case "refused_after_proof":
        return qsTr("While the proof was made something changed, and the program would refuse this now. Look at the numbers as they are, then try again if you still want to.")
    case "wallet_busy":
        return qsTr("The wallet is making a proof and can't do anything else until it is done.")
    case "private_payer_missing":
        return qsTr("A private bid has to pay its own network fee, or the fee payer's name would be on it.")
    case "private_payer_not_possible":
        return qsTr("A private account can't pay the network fee of this. Choose a public one.")
    case "holding_must_be_public":
        return qsTr("That has to be a public account: how much it gets is only known when the transaction is settled, and a private account can't take that.")
    case "change_holding_missing":
        return qsTr("Choose a public account for the change of a private bid.")
    case "invalid_private_account":
    case "private_account_unread":
    case "private_sync_failed":
        return qsTr("Your private accounts couldn't be read. The app keeps trying.")
    case "private_state_not_saved":
        return qsTr("The app couldn't write down where your private account stands, and without that it couldn't tell later whether something went through. Check that the disk isn't full.")
    case "program_header_unavailable":
    case "program_binary_mismatch":
    case "program_not_the_pinned_one":
        return qsTr("The program's code couldn't be read from the network, or isn't the code this app knows it by. The app doesn't run it.")
    case "program_not_known":
        return qsTr("This app doesn't know one of the programs here, so it doesn't use it. Nothing was sent.")
    case "clock_not_known":
        return qsTr("The network's clock program is another one than this app knows, so private transactions have to wait. Nothing was sent. Install an update of this app, or name the new clock's image in its settings. Everything from public accounts goes on.")
    case "invalid_program_images":
        return qsTr("The list of program images set on this computer can't be read. Nothing was sent.")
    case "holding_exists": return qsTr("This account already holds a token. An account can hold only one.")
    case "nothing_moved": return qsTr("Enter how much to move.")
    case "recipient_not_ready": return qsTr("The account can't hold this token yet.")
    case "refused_by_program":
        return qsTr("The program refused this when the wallet tried it out.")
            + (clean(reason) !== "" ? " " + qsTr("It said: %1").arg(clean(reason)) : "")
    case "dry_run_failed":
        if (/FFI error 99$/.test(clean(reason)))
            return qsTr("The wallet tried this out and it failed, so the app doesn't send it. For a private account the wallet doesn't say why. Most often the account has too few tokens, or too little for the fee, or the auction has just changed.")
        return qsTr("The wallet couldn't try this out, so the app doesn't send it.")
            + (clean(reason) !== "" ? " " + qsTr("It said: %1").arg(clean(reason)) : "")
    case "wallet_submission_failed":
        return clean(reason) !== "" ? qsTr("The wallet did not send it: %1").arg(clean(reason))
            : qsTr("The wallet did not send it, and gave no reason.")
    case "preview_changed":
        return qsTr("Something changed since you saw this. Look at the new numbers, then press the button again.")
    case "fee_rose":
        return qsTr("The network fee went up past the most that was shown. Look at the new fee, then press the button again.")
    // The transaction.
    case "transaction_reverted":
        return qsTr("It was in a block, but the program refused it by then. Nothing else happened: no tokens moved, and only the network fee is gone.")
    case "submission_unknown":
        return qsTr("The wallet didn't say whether the transaction was sent. It may still go through, or the network may have refused it. The app keeps checking, and sends nothing else until it knows.")
    case "inclusion_timeout":
        return qsTr("No confirmation yet. The network doesn't answer, or it hasn't taken the transaction for unusually long. It was sent and may still go through. The app keeps checking, and sends nothing else until it knows.")
    case "still_working":
        return qsTr("This computer is still making the proof for this, from before the app was closed. Nothing is sent before the proof is done. The app waits for it, and sends nothing else until then.")
    case "restored":
        return qsTr("The app was closed before it had a result for this. It may have been sent. It is checking what became of it, and sends nothing else until it knows.")
    case "untouched":
        return qsTr("It wasn't carried out. At least ten blocks have come since the app was opened, and none of the accounts it would have gone out from has sent anything. Most likely the app was closed before it was sent. You can press \"Stop waiting\" and do it again from the same accounts: if the first one was sent after all, the network takes only one of the two.")
    case "receipt_unavailable":
        return qsTr("The network can't be asked whether a transaction succeeded. The app can only see when it is no longer waiting.")
    case "outcome_unreadable":
        return qsTr("The transaction is probably no longer waiting: it went through, failed, or was replaced by another one from the same account. The app can't tell which. Check your token balances and the auction before you try again, so that you don't do it twice.")
    case "transaction_replaced":
        return qsTr("Another transaction from the same account probably went first, so this one can no longer go through. Check your token balances before you try again.")
    case "other_chain":
        return qsTr("The account is at an earlier state here than when this was sent. Either the wallet is on another network now, or the network started over. The app keeps its note and keeps checking.")
    case "interrupted": return qsTr("That transaction went through. It was sent before the app was restarted, or by another running copy of it. Look at the numbers as they are now before you go on.")
    case "operation_running": return qsTr("Another action is still running. Wait until it is settled.")
    case "operation_unresolved": return qsTr("The last transaction isn't settled yet. Wait until it is, or stop waiting for it first.")
    case "start_unknown":
        return qsTr("The app's background part didn't answer in time. If it sent something after all, that shows at the top of this page. Wait a moment before you press again.")
    case "earlier_transaction":
        return qsTr("An earlier transaction you stopped waiting for has been settled since: it went through, or another one took its place. Nothing new was sent. Look at the numbers as they are now, then press the button again.")
    case "earlier_settled":
        return qsTr("Nothing new was sent. A transaction you stopped waiting for isn't waiting any more. Read the notice about it first.")
    case "earlier_waiting":
        return qsTr("An earlier transaction you stopped waiting for can still go through. Nothing new was sent. Read the notice about it, then press the button again if you want to go on.")
    // The app's notes.
    case "records_unread":
        return qsTr("The app can't tell yet whether an earlier transaction is still on its way, so it sends nothing. It needs the network's address, the program and its own notes on this device for that, and keeps trying.")
    case "records_damaged":
        return qsTr("The app's notes about sent transactions on this device are damaged: %1. One may still be on its way. Compare your token balances with what you last did, and wait a few minutes if you sent something recently. When you go on, the app keeps the damaged file under another name and takes over what it can still read.").arg(clean(reason))
    case "records_denied":
        return qsTr("The app isn't allowed to read its notes about sent transactions: %1. Until it can, it can't tell whether one is still on its way, so it sends nothing. Give your user permission to read and write that file and its folder. The app tries again by itself.").arg(clean(reason))
    case "aside_failed":
        return qsTr("That didn't work, and nothing was changed: the app couldn't keep a copy of the damaged file and write a new one. Check that the disk isn't full and that the app may write to this file and its folder: %1. Then try again.").arg(clean(reason))
    case "records_busy":
        return qsTr("Another running copy of this app is using the notes about sent transactions. Nothing was sent from here. Try again in a moment.")
    case "records_taken":
        return qsTr("Another running copy of this app just sent a transaction that isn't settled yet. Nothing was sent from here. Wait until it is settled, then look at the numbers again.")
    case "stopped_elsewhere":
        return qsTr("You stopped waiting for this in another running copy of the app, so nothing more is sent for it. Look at the numbers as they are now, then go on from there if you still want to.")
    case "check_unanswered":
        return qsTr("The network didn't answer when the app checked this just before sending it, so nothing was sent for it. Try again when it answers.")
            + (clean(reason) !== "" ? " " + qsTr("The app's answer was: %1").arg(clean(reason)) : "")
    case "not_recorded":
        return qsTr("The app couldn't write down what it was about to send, so it sent nothing. Without that note it couldn't tell later whether it went through. Check that the disk isn't full and that the app may write to this file and its folder: %1").arg(clean(reason))
    // Reading.
    case "account_read_failed":
    case "sequencer_unreachable":
        return qsTr("The network doesn't answer. The app keeps trying.")
    case "sequencer_bad_reply":
    case "response_too_big":
    case "block_unavailable":
    case "chain_moved_while_reading":
        return qsTr("The network's answer couldn't be used. The app keeps trying.")
    case "sequencer_unknown":
        return qsTr("The app doesn't know which network to ask yet. Connect your wallet.")
    case "sequencer_not_configured":
    case "invalid_sequencer_url":
        return qsTr("The app needs the address of the network the wallet is on. Set LIQUIDATION_SEQUENCER_RPC_URL for Basecamp and restart it.")
    case "config_missing":
        return qsTr("This app doesn't know which liquidation program to use. Set LIQUIDATION_PROGRAM_ID for Basecamp and restart it.")
    case "invalid_start_block":
    case "start_block_ahead_of_chain":
        return qsTr("The block to start reading at isn't one of this network's. Check LIQUIDATION_START_BLOCK and restart Basecamp.")
    case "not_initialized":
        return qsTr("The liquidation program hasn't been set up on this network.")
    case "node_behind":
        return qsTr("The network's node is behind and only has older numbers than these. The app keeps trying.")
    case "not_scanned_yet": return qsTr("The blocks haven't been read yet.")
    case "too_many_auctions": return qsTr("This loan has been liquidated more often than the app can follow.")
    default: return qsTr("Something went wrong (%1).").arg(text)
    }
}

// What stands in the way of an action as previewed, or empty.
function objection(preview) {
    if (!preview || preview.accepted === true)
        return ""
    var first = (preview.refusals || [])[0]
    return first ? explain(first.code, first.message, preview.kind) : explain("refused_by_program")
}

// A bid that somebody else's makes impossible. With little left, rounding alone can take it under
// its minimum, and then waiting is no help.
function refusedAfter(then) {
    var first = (then.refusals || [])[0]
    var why = first && first.code === "below_minimum" ? qsTr("What is left would give less than your \"at least\".") : objection(then)
    return qsTr("Then your bid is refused: %1 You lose only the fee.").arg(why)
}

// An account that wasn't read may hold what is asked for.
function unreadHoldings(count) {
    return (Number(count) === 1 ? qsTr("One of your accounts couldn't be read, and none of the others holds the token this needs.")
        : qsTr("%1 of your accounts couldn't be read, and none of the others holds the token this needs.").arg(count))
        + " " + qsTr("The app can't tell whether you have one. It keeps trying.")
}

// The answer to a click that sent nothing.
function refusal(result) {
    var code = clean(result.error)
    var why = code === "preview_changed" ? objection(result.preview) : ""
    if (why !== "")
        return qsTr("Nothing was sent.") + " " + why
    // The texts of these are for reading as well, and don't say it.
    var reads = ["backend_error", "account_read_failed", "sequencer_unreachable", "sequencer_bad_reply",
        "response_too_big", "block_unavailable", "chain_moved_while_reading", "wallet_unavailable", "bad_request",
        "fee_payer_unread", "fee_payer_changed", "preview_changed", "fee_rose", "fee_payer_required", "fee_payer_short"]
    return (reads.indexOf(code) >= 0 ? qsTr("Nothing was sent.") + " " : "") + explain(code, result.reason, (result.preview || {}).kind)
}
