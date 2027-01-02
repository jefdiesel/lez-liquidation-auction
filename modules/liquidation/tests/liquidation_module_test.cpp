#include "liquidation_module_impl.h"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <unistd.h>

#include <atomic>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <optional>
#include <set>
#include <string>
#include <thread>
#include <utility>

#include <logos_test.h>

#include "chain_fixture.h"
#include "logos_sdk.h"

namespace {

using json = nlohmann::json;
const std::string TX(64, 'a');
constexpr char LOADER[] = "JAQ5MVHbCkSYRzXunsrNuM2m1LS859PGveHfoYPAmcvZ";
constexpr char OTHER_PROGRAM[] = "3JF3sEqM796hk5WFqA6EtmEwJQ9quALszsfJyvXNQKy3";
constexpr char CLOCK_PROGRAM[] = "7timEoFDdtDAjQdKWNB5GFAHBAtZy6j1hfu6UKvjoki2";
// The fixture's auction is of this position's collateral.
constexpr char OWNER[] = "8LLGzHhEvbxgnS9VijKK1xAsn3YJg8tNzFtJrSByjSGt";
const std::string OWNER_HEX = "6cf5a38f3a7b27c1d559f121a9cf3590393af9e49456f35685cf1b779779f82d";
// Another stablecoin holding, a public one.
constexpr char CHANGE[] = "6gBq2J7rg3x2ic1de6QBSXq5WLfuaLfswGz7tvmKkz6P";
const std::string CHANGE_HEX = "5454545454545454545454545454545454545454545454545454545454545454";

// The sequencer's JSON-RPC endpoint on a loopback port, answering from the fixture.
class Sequencer {
public:
    Sequencer() : accounts(json::parse(fixture::ACCOUNTS)), blocks(json::parse(fixture::BLOCKS)) {
        listener_ = socket(AF_INET, SOCK_STREAM, 0);
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        socklen_t size = sizeof(address);
        if (listener_ < 0 || bind(listener_, reinterpret_cast<sockaddr*>(&address), size) != 0
            || listen(listener_, 16) != 0
            || getsockname(listener_, reinterpret_cast<sockaddr*>(&address), &size) != 0)
            throw std::runtime_error("the test endpoint does not start");
        port_ = ntohs(address.sin_port);
        thread_ = std::thread([this] { serve(); });
    }

    ~Sequencer() {
        stopping_ = true;
        const int wake = socket(AF_INET, SOCK_STREAM, 0);
        sockaddr_in address{};
        address.sin_family = AF_INET;
        address.sin_port = htons(port_);
        address.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
        connect(wake, reinterpret_cast<sockaddr*>(&address), sizeof(address));
        thread_.join();
        close(wake);
        close(listener_);
    }

    Sequencer(const Sequencer&) = delete;
    Sequencer& operator=(const Sequencer&) = delete;

    std::string url() const { return "http://127.0.0.1:" + std::to_string(port_); }

    json accounts;
    json blocks;
    json receipt;
    std::atomic<int> blocks_served{0};
    std::atomic<int> accounts_served{0};
    std::mutex asked_mutex;
    std::set<std::string> asked;
    // Every request fails.
    std::atomic<bool> down{false};

private:
    json answer(const json& call) {
        const auto method = call.at("method").get<std::string>();
        const auto& params = call.at("params");
        json result;
        if (method == "getLastBlockId") {
            result = blocks.size();
        } else if (method == "getBlockRange") {
            result = json::array();
            for (auto id = params.at(0).get<std::size_t>(); id <= params.at(1).get<std::size_t>(); ++id) {
                result.push_back(blocks.at(id - 1));
                ++blocks_served;
            }
        } else if (method == "getAccount") {
            ++accounts_served;
            const std::lock_guard<std::mutex> lock(asked_mutex);
            asked.insert(params.at(0).get<std::string>());
            result = accounts.value(params.at(0).get<std::string>(), json());
        } else if (method == "getTransactionReceipt") {
            result = receipt;
        }
        return {{"jsonrpc", "2.0"}, {"id", call.at("id")}, {"result", result}};
    }

    void serve() {
        while (true) {
            const int client = accept(listener_, nullptr, nullptr);
            if (stopping_) {
                if (client >= 0) close(client);
                return;
            }
            if (client < 0) continue;
            reply(client);
            close(client);
        }
    }

    void reply(int client) {
        std::string request;
        char buffer[4096];
        std::size_t body = std::string::npos;
        std::size_t length = 0;
        while (body == std::string::npos || request.size() < body + length) {
            const auto count = recv(client, buffer, sizeof(buffer), 0);
            if (count <= 0) return;
            request.append(buffer, static_cast<std::size_t>(count));
            if (body != std::string::npos) continue;
            const auto end = request.find("\r\n\r\n");
            if (end == std::string::npos) continue;
            body = end + 4;
            std::string head = request.substr(0, end);
            for (auto& character : head) character = static_cast<char>(std::tolower(character));
            length = std::stoul(head.substr(head.find("content-length:") + 15));
        }
        if (down) return;
        const json calls = json::parse(request.substr(body, length));
        json answers;
        if (calls.is_array()) {
            for (const auto& call : calls) answers.push_back(answer(call));
        } else {
            answers = answer(calls);
        }
        const auto text = answers.dump();
        const auto response = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n"
                              "Content-Length: " + std::to_string(text.size()) + "\r\n\r\n" + text;
        std::size_t sent = 0;
        while (sent < response.size()) {
            const auto count = send(client, response.data() + sent, response.size() - sent, 0);
            if (count <= 0) return;
            sent += static_cast<std::size_t>(count);
        }
    }

    int listener_ = -1;
    std::uint16_t port_ = 0;
    std::atomic<bool> stopping_{false};
    std::thread thread_;
};

class ScopedEnvironment {
public:
    ScopedEnvironment(std::string name, const char* value) : name_(std::move(name)) {
        if (const char* previous = std::getenv(name_.c_str()); previous != nullptr) previous_ = previous;
        set(value);
    }
    ~ScopedEnvironment() { set(previous_ ? previous_->c_str() : nullptr); }
    ScopedEnvironment(const ScopedEnvironment&) = delete;
    ScopedEnvironment& operator=(const ScopedEnvironment&) = delete;

private:
    void set(const char* value) {
        if (value == nullptr) unsetenv(name_.c_str());
        else setenv(name_.c_str(), value, 1);
    }

    std::string name_;
    std::optional<std::string> previous_;
};

json dryRun(const char* revert_reason, const char* held = "2000000") {
    return {{"success", revert_reason == nullptr},
            {"is_dry_run", true},
            {"dry_run", {{"fee_at_head", "1400000"},
                         {"reserve_at_head", held},
                         {"revert_reason", revert_reason == nullptr ? json() : json(revert_reason)}}},
            {"fee", {{"max_fee", "4000000"}}}};
}

struct Fixture {
    Sequencer sequencer;
    ScopedEnvironment program{"LIQUIDATION_PROGRAM_ID", fixture::PROGRAM};
    ScopedEnvironment start{"LIQUIDATION_START_BLOCK", "1"};
    ScopedEnvironment endpoint{"LIQUIDATION_SEQUENCER_RPC_URL", nullptr};
    LogosModules modules;
    LiquidationModuleImpl module;

    Fixture() {
        module._logosCoreSetLogosModulesPtr_(&modules);
        auto& wallet = modules.lez_core;
        wallet.sequencer = sequencer.url();
        wallet.base58_ids = {{fixture::PROGRAM, fixture::PROGRAM_HEX}, {fixture::PAYER, fixture::PAYER_HEX}};
        for (const auto* id : {fixture::PAYER_HEX, fixture::BIDDER_HEX, fixture::POSITION_HEX})
            wallet.inventory.push_back({{"account_id", id}, {"is_public", true}});
        wallet.dry_run_reply = dryRun(nullptr).dump();
        wallet.reply = json{{"success", true}, {"tx_hash", TX}}.dump();
    }

    TestLezCore& wallet() { return modules.lez_core; }

    LogosMap liquidation() {
        return {{"positionId", fixture::POSITION}, {"rewardToId", fixture::REWARD}, {"feePayerId", fixture::PAYER}};
    }
    LogosMap bid() {
        return {{"auctionId", fixture::AUCTION}, {"bidderId", fixture::BIDDER}, {"pay", "400000000"},
                {"minimumCollateral", "1"}, {"collateralToId", fixture::REWARD}, {"feePayerId", fixture::PAYER}};
    }
};

// The run of a transaction that a private account pays for.
json privateRun(const char* held = "900000") {
    return {{"success", true},
            {"is_dry_run", true},
            {"dry_run", {{"fee_at_head", "500000"},
                         {"reserve_at_head", "0"},
                         {"headroom_reserve", held},
                         {"revert_reason", json()}}},
            {"fee", {{"kind", "private"}, {"reserve", held}}}};
}

json error(const char* reason) { return {{"success", false}, {"error", reason}}; }

// The bidder's account is a private one of the wallet's: the chain doesn't have it.
// The image of the fixture's programs, as whoever runs the module would name it.
const std::string IMAGE = "898242161ff9f50824e6f4d4a5a1081220edebd88c5e3a859f732219cd199b4e";
const std::string IMAGES = std::string(fixture::PROGRAM) + "=" + IMAGE + ", " + fixture::TOKEN + "=" + IMAGE + ","
    + CLOCK_PROGRAM + "=" + IMAGE;

struct PrivateFixture : Fixture {
    ScopedEnvironment images{"LIQUIDATION_PROGRAM_IMAGES", IMAGES.c_str()};

    PrivateFixture() {
        wallet().base58_ids[fixture::BIDDER] = fixture::BIDDER_HEX;
        wallet().base58_ids[fixture::REWARD] = fixture::REWARD_HEX;
        wallet().base58_ids[CHANGE] = CHANGE_HEX;
        sequencer.accounts[CHANGE] = sequencer.accounts.at(fixture::BIDDER);
        makePrivate(fixture::BIDDER, fixture::BIDDER_HEX);
        wallet().private_balance = "900000";
        wallet().dry_run_reply = privateRun().dump();
        // Every program is the same one instruction, in two parts.
        const auto state = [&](const std::vector<int>& bytes) {
            return json{{"nonce", 0}, {"data", {{"actor_states", {{LOADER, bytes}}}}}};
        };
        std::vector<int> header{0,  137, 130, 66,  22, 31,  249, 245, 8,   36,  230, 244, 212, 165, 161, 8, 18,
                                32, 237, 235, 216, 140, 94, 58,  133, 159, 115, 34,  25,  205, 25,  155, 78};
        header.insert(header.end(), 32, 2);
        header.push_back(1);
        for (const auto* id : {fixture::PROGRAM, fixture::TOKEN, CLOCK_PROGRAM}) sequencer.accounts[id] = state(header);
        std::vector<int> first{1,  60, 0, 0, 0, 127, 69, 76, 70, 1, 1, 1, 0, 0, 0, 0, 0, 0,  0, 0, 0, 2,
                               0,  243, 0, 1, 0, 0, 0, 0, 0, 32, 0, 52, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
                               0,  52, 0, 32, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 84, 0, 0, 0, 1};
        first.insert(first.end(), 32, 3);
        sequencer.accounts["8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR"] = state(first);
        sequencer.accounts["CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8"]
            = state({1, 28, 0, 0, 0, 0, 0, 32, 0, 0, 0, 32, 0, 4, 0, 0, 0, 4, 0, 0, 0, 5, 0, 0, 0, 4, 0, 0, 0, 115, 0, 0, 0, 0});
    }

    void makePrivate(const std::string& name, const std::string& hex) {
        const auto on_chain = sequencer.accounts.at(name);
        sequencer.accounts.erase(name);
        std::string data;
        for (const int byte : on_chain.at("data").at("actor_states").at(fixture::TOKEN).get<std::vector<int>>()) {
            constexpr char digits[] = "0123456789abcdef";
            data += {digits[byte / 16], digits[byte % 16]};
        }
        wallet().private_accounts[hex]
            = {{"nonce", "77"}, {"actor_states", {{{"program", fixture::TOKEN_HEX}, {"data", data}}}}};
        auto& inventory = wallet().inventory;
        for (auto account = inventory.begin(); account != inventory.end(); ++account)
            if (account->at("account_id") == hex) {
                inventory.erase(account);
                break;
            }
        inventory.push_back({{"account_id", hex}, {"is_public", false}});
    }

    LogosMap privateBid() {
        auto request = bid();
        request["feePayerId"] = fixture::BIDDER;
        request["changeToId"] = CHANGE;
        return request;
    }

    std::map<std::string, std::string> sentKinds() {
        std::map<std::string, std::string> kinds;
        for (const auto& account : wallet().submissions.back().accounts) {
            const auto described = json::parse(account);
            kinds[described.at("account_id")] = described.at("kind");
        }
        return kinds;
    }

    void answer(const std::string& text) {
        logos::AsyncResult<std::string> result;
        result.value = text;
        wallet().answer(result);
    }
};

// A deployment with a ledger: the fixture's own is from before it, so its state is made up here.
struct LedgerFixture : Fixture {
    // The addresses that the fixture's program gives its ledger and its first debt auction.
    static constexpr char LEDGER[] = "ELkxanMKEFSp9ujqoze3Zjqm61oYga9gSDds9cBvABRZ";
    static constexpr char DEBT_AUCTION[] = "Hhzw3UNK71D8SwK8SdYsVaAxbAQ5YGifXU9tH58WVVp4";
    const std::string protocol_token = std::string(64, '6');
    const std::string surplus_holding = std::string(64, '7');

    using Bytes = std::vector<int>;
    static void id(Bytes& bytes, const std::string& hex) {
        for (std::size_t at = 0; at < hex.size(); at += 2) bytes.push_back(std::stoi(hex.substr(at, 2), nullptr, 16));
    }
    static void number(Bytes& bytes, unsigned __int128 value, int size) {
        for (int at = 0; at < size; ++at, value >>= 8) bytes.push_back(static_cast<int>(value & 0xff));
    }
    static unsigned __int128 whole() {
        unsigned __int128 one = 1;
        for (int at = 0; at < 27; ++at) one *= 10;
        return one;
    }
    static void schedule(Bytes& bytes, int first, int ratio, int limit) {
        number(bytes, whole() * first, 16);
        number(bytes, whole() / 2 * ratio, 16);
        number(bytes, 60000, 8);
        number(bytes, whole() * limit, 16);
    }
    void put(const char* account, const Bytes& bytes) {
        sequencer.accounts[account] = {{"nonce", 0}, {"data", {{"actor_states", {{fixture::PROGRAM, bytes}}}}}};
    }

    void ledger(int bad_debt, int debt_on_auction, int debt_auctions, bool with_token = true) {
        Bytes bytes{3};
        for (const auto* of : {fixture::ENGINE_HEX, fixture::STABLECOIN_HEX, fixture::TOKEN_HEX}) id(bytes, of);
        id(bytes, std::string(64, '8'));
        id(bytes, surplus_holding);
        bytes.push_back(with_token ? 1 : 0);
        if (with_token) {
            id(bytes, protocol_token);
            number(bytes, 10, 16);
            number(bytes, 20, 16);
            schedule(bytes, 8, 1, 1);
            number(bytes, 100, 16);
            schedule(bytes, 1, 4, 8);
        }
        for (const int amount : {bad_debt, debt_on_auction, 0}) number(bytes, static_cast<unsigned>(amount), 16);
        number(bytes, 0, 8);
        number(bytes, static_cast<unsigned>(debt_auctions), 8);
        bytes.push_back(0);
        put(LEDGER, bytes);
    }

    // Opened at the start of time, so its price is at the cap of 8 and it can be closed.
    void debtAuction() {
        Bytes bytes{5};
        number(bytes, 0, 8);
        id(bytes, fixture::TOKEN_HEX);
        id(bytes, protocol_token);
        schedule(bytes, 1, 4, 8);
        number(bytes, 1000, 8);
        for (const int amount : {100, 10, 20, 0}) number(bytes, static_cast<unsigned>(amount), 16);
        bytes.push_back(0);
        put(DEBT_AUCTION, bytes);
    }

    LogosMap paid() { return {{"feePayerId", fixture::PAYER}}; }
};

}  // namespace

LOGOS_TEST(a_deployment_from_before_the_ledger_says_that_it_has_no_such_auctions) {
    Fixture f;
    const auto read = f.module.system();
    LOGOS_ASSERT_EQ(read.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(read.at("system").at("available"), json(false));
    LOGOS_ASSERT_EQ(read.at("system").at("reason"), json("no_ledger"));
    const LogosMap payer{{"feePayerId", fixture::PAYER}};
    const LogosMap surplus{{"kind", "surplus"}, {"feePayerId", fixture::PAYER}};
    const LogosMap lot{{"auctionId", fixture::AUCTION}, {"feePayerId", fixture::PAYER}};
    for (const auto& answer : {f.module.previewSettle(payer), f.module.settle(payer), f.module.previewStartAuction(surplus),
                               f.module.startAuction(surplus), f.module.previewCloseAuction(lot), f.module.closeAuction(lot)})
        LOGOS_ASSERT_EQ(answer.at("error"), json("no_system_auctions"));
    LOGOS_ASSERT_EQ(f.module.tokenHoldings({{"accountIds", {fixture::BIDDER}}}).at("protocolTokens"), json());
    LOGOS_ASSERT(f.wallet().dry_runs.empty() && f.wallet().submissions.empty());
}

LOGOS_TEST(bad_debt_is_settled_and_auctions_start_and_close_with_the_payer_alone) {
    LedgerFixture f;
    f.ledger(1000000000, 0, 0);
    auto read = f.module.system().at("system");
    LOGOS_ASSERT_EQ(read.at("badDebt"), json("1000000000"));
    // Nobody has minted the last two minutes of fees yet, and they count.
    const auto fees = std::stoll(read.at("surplus").get<std::string>());
    LOGOS_ASSERT_EQ(read.at("surplusMinted"), json("0"));
    LOGOS_ASSERT(fees > 0 && fees < 1000000);
    LOGOS_ASSERT_EQ(read.at("surplusAuction"), json());
    LOGOS_ASSERT_EQ(read.at("startDebtRefusals").size(), std::size_t{0});
    LOGOS_ASSERT_EQ(read.at("startSurplusRefusals").at(0).at("code"), json("bad_debt_first"));
    LOGOS_ASSERT_EQ(read.at("settleRefusals").size(), std::size_t{0});

    auto request = f.paid();
    request["kind"] = "debt";
    const auto preview = f.module.previewStartAuction(request);
    LOGOS_ASSERT_EQ(preview.at("accepted"), json(true));
    LOGOS_ASSERT_EQ(preview.at("auctionId"), json(LedgerFixture::DEBT_AUCTION));
    LOGOS_ASSERT(!preview.contains("plan"));
    LOGOS_ASSERT(f.wallet().submissions.empty());
    request["agreed"] = {{"auctionId", fixture::AUCTION}};
    LOGOS_ASSERT_EQ(f.module.startAuction(request).at("error"), json("preview_changed"));
    LOGOS_ASSERT(f.wallet().submissions.empty());
    request["agreed"] = {{"auctionId", LedgerFixture::DEBT_AUCTION}};
    LOGOS_ASSERT_EQ(f.module.startAuction(request).at("transactionId"), json(TX));

    f.ledger(1000000000, 100, 1);
    f.debtAuction();
    read = f.module.system().at("system");
    LOGOS_ASSERT_EQ(read.at("debtAuction").at("left"), json("90"));
    LOGOS_ASSERT_EQ(read.at("debtAuction").at("closable"), json(true));
    LOGOS_ASSERT_EQ(read.at("debtAuction").at("nextPrice"), json());
    request = f.paid();
    request["auctionId"] = LedgerFixture::DEBT_AUCTION;
    LOGOS_ASSERT_EQ(f.module.previewCloseAuction(request).at("returned"), json("90"));
    LOGOS_ASSERT_EQ(f.module.closeAuction(request).at("transactionId"), json(TX));

    // The surplus holding has something now.
    LedgerFixture::Bytes holding{1};
    LedgerFixture::id(holding, std::string(64, '8'));
    LedgerFixture::number(holding, 50, 16);
    f.sequencer.accounts["93MB2qRDNVLxbmmPuYpLdAqn3u2x9ZhaVZK5wELHueP8"]
        = {{"nonce", 0}, {"data", {{"actor_states", {{fixture::TOKEN, holding}}}}}};
    LOGOS_ASSERT_EQ(f.module.previewSettle(f.paid()).at("settled"), json(std::to_string(fees + 50)));
    LOGOS_ASSERT_EQ(f.module.settle(f.paid()).at("badDebtAfter"), json(std::to_string(1000000000 - fees - 50)));

    LOGOS_ASSERT_EQ(f.wallet().submissions.size(), std::size_t{3});
    for (const auto& sent : f.wallet().submissions) {
        LOGOS_ASSERT_EQ(sent.payer, std::string(fixture::PAYER_HEX));
        for (const bool grant : sent.grants) LOGOS_ASSERT(!grant);
    }
    // Nothing else is read into a request.
    request["surprise"] = "1";
    LOGOS_ASSERT_EQ(f.module.previewCloseAuction(request).at("error"), json("bad_request"));
    LOGOS_ASSERT_EQ(f.module.settle(request).at("error"), json("bad_request"));
    f.ledger(300, 0, 0, false);
    LOGOS_ASSERT_EQ(f.module.system().at("system").at("auctionsAvailable"), json(false));
    LOGOS_ASSERT_EQ(f.module.previewStartAuction({{"kind", "debt"}}).at("error"), json("no_protocol_token"));
}

LOGOS_TEST(a_bid_at_a_debt_auction_goes_the_way_of_any_bid) {
    LedgerFixture f;
    f.ledger(200, 100, 1);
    f.debtAuction();
    auto request = f.bid();
    request["auctionId"] = LedgerFixture::DEBT_AUCTION;
    request["pay"] = "95";
    // It holds collateral, not protocol tokens.
    LOGOS_ASSERT_EQ(f.module.previewBid(request).at("kind"), json("debt"));
    request.erase("feePayerId");
    auto preview = f.module.previewBid(request);
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("invalid_collateral_holding"));
    LedgerFixture::Bytes holding{1};
    LedgerFixture::id(holding, f.protocol_token);
    LedgerFixture::number(holding, 0, 16);
    f.sequencer.accounts[fixture::REWARD]["data"]["actor_states"] = {{fixture::TOKEN, holding}};
    preview = f.module.previewBid(request);
    LOGOS_ASSERT_EQ(preview.at("accepted"), json(true));
    LOGOS_ASSERT_EQ(preview.at("paid"), json("90"));
    LOGOS_ASSERT_EQ(preview.at("change"), json("5"));
    LOGOS_ASSERT_EQ(preview.at("collateral"), json("720"));
    request["feePayerId"] = fixture::PAYER;
    auto unnamed = request;
    unnamed.erase("minimumCollateral");
    LOGOS_ASSERT_EQ(f.module.placeBid(unnamed).at("error"), json("minimum_missing"));
    LOGOS_ASSERT_EQ(f.module.placeBid(request).at("transactionId"), json(TX));
    const auto& sent = f.wallet().submissions.at(0);
    for (std::size_t i = 0; i < sent.grants.size(); ++i)
        LOGOS_ASSERT_EQ(static_cast<bool>(sent.grants[i]), sent.accounts[i] == fixture::BIDDER_HEX);
    LOGOS_ASSERT_EQ(f.module.tokenHoldings({{"accountIds", {fixture::REWARD}}}).at("protocolTokens").size(), std::size_t{1});
}

LOGOS_TEST(the_scan_finds_the_loan_and_the_auction) {
    Fixture f;
    LOGOS_ASSERT_EQ(f.module.overview().at("error"), json("not_scanned_yet"));
    const auto scanned = f.module.sync(LogosMap::object());
    LOGOS_ASSERT_EQ(scanned.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(scanned.at("upToDate"), json(true));
    LOGOS_ASSERT_EQ(scanned.at("scannedTo"), json(2));
    LOGOS_ASSERT(!scanned.contains("cursor"));

    const auto view = f.module.overview();
    LOGOS_ASSERT_EQ(view.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(view.at("coverage"), json("complete"));
    LOGOS_ASSERT_EQ(view.at("unlistedDebt"), json("0"));
    LOGOS_ASSERT_EQ(view.at("loans").size(), std::size_t{1});
    LOGOS_ASSERT_EQ(view.at("loans").at(0).at("positionId"), json(fixture::POSITION));
    LOGOS_ASSERT_EQ(view.at("auctions").at(0).at("auctionId"), json(fixture::AUCTION));
    LOGOS_ASSERT_EQ(view.at("auctions").at(0).at("status"), json("open"));
    LOGOS_ASSERT(!view.contains("cursor"));

    // A second call reads only new blocks.
    const int served = f.sequencer.blocks_served;
    LOGOS_ASSERT_EQ(f.module.sync(LogosMap::object()).at("status"), json("ok"));
    LOGOS_ASSERT(f.sequencer.blocks_served - served <= 1);
}

LOGOS_TEST(a_persons_own_auctions_are_found_before_the_blocks_are_read) {
    Fixture f;
    const auto own = [&](const json& ids) { return f.module.ownAuctions({{"positionIds", ids}}); };
    const auto early = own({OWNER});
    LOGOS_ASSERT_EQ(early.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(early.at("coverage"), json("not_scanned"));
    LOGOS_ASSERT_EQ(f.module.sync(LogosMap::object()).at("upToDate"), json(true));
    const auto sure = own({OWNER});
    LOGOS_ASSERT_EQ(sure.at("coverage"), json("complete"));
    LOGOS_ASSERT_EQ(sure.at("auctions").size(), std::size_t{1});
    LOGOS_ASSERT_EQ(sure.at("auctions").at(0).at("auctionId"), json(fixture::AUCTION));
    LOGOS_ASSERT_EQ(sure.at("auctions").at(0).at("status"), json("open"));
    // Nobody else's.
    LOGOS_ASSERT_EQ(own({fixture::PAYER}).at("auctions"), json::array());
    LOGOS_ASSERT_EQ(own(json::array()).at("auctions"), json::array());
    LOGOS_ASSERT_EQ(own({"nonsense"}).at("error"), json("invalid_account_id"));
    LOGOS_ASSERT_EQ(own("nonsense").at("error"), json("bad_request"));
    LOGOS_ASSERT_EQ(f.module.ownAuctions(LogosMap::object()).at("error"), json("bad_request"));
}

LOGOS_TEST(the_scan_continues_after_a_restart_and_survives_a_broken_file) {
    std::string pattern = (std::filesystem::temp_directory_path() / "liquidation-XXXXXX").string();
    LOGOS_ASSERT(mkdtemp(pattern.data()) != nullptr);
    const auto file = std::filesystem::path(pattern) / "liquidation-scan.json";
    {
        Fixture f;
        f.module._logosCoreSetContext_("", "test", pattern);
        LOGOS_ASSERT_EQ(f.module.sync(LogosMap::object()).at("status"), json("ok"));
        LOGOS_ASSERT(std::filesystem::exists(file));
    }
    {
        Fixture f;
        f.module._logosCoreSetContext_("", "test", pattern);
        LOGOS_ASSERT_EQ(f.module.overview().at("loans").size(), std::size_t{1});
        // Another deployment's scan is not this one's.
        ScopedEnvironment other{"LIQUIDATION_PROGRAM_ID", fixture::POSITION_HEX};
        LOGOS_ASSERT_EQ(f.module.overview().at("error"), json("not_scanned_yet"));
    }
    std::ofstream(file) << "{\"cut";
    Fixture f;
    f.module._logosCoreSetContext_("", "test", pattern);
    LOGOS_ASSERT_EQ(f.module.overview().at("error"), json("not_scanned_yet"));
    LOGOS_ASSERT_EQ(f.module.sync(LogosMap::object()).at("upToDate"), json(true));
    std::filesystem::remove_all(pattern);
}

LOGOS_TEST(settings_that_are_missing_or_ambiguous_are_named) {
    Fixture f;
    LOGOS_ASSERT_EQ(f.module.deployment().at("deployment").at("houseId"), json(fixture::HOUSE));
    LOGOS_ASSERT_EQ(f.module.programInfo().at("programIdHex"), json(fixture::PROGRAM_HEX));
    {
        ScopedEnvironment unset{"LIQUIDATION_PROGRAM_ID", nullptr};
        LOGOS_ASSERT_EQ(f.module.programInfo().at("error"), json("config_missing"));
        LOGOS_ASSERT_EQ(f.module.deployment().at("error"), json("config_missing"));
        LOGOS_ASSERT_EQ(f.module.sync(LogosMap::object()).at("error"), json("config_missing"));
    }
    {
        ScopedEnvironment bad{"LIQUIDATION_START_BLOCK", "-1"};
        LOGOS_ASSERT_EQ(f.module.sync(LogosMap::object()).at("error"), json("invalid_start_block"));
    }
    // A wallet with its own sequencer may be configured for another network.
    f.wallet().local_sequencer = true;
    LOGOS_ASSERT_EQ(f.module.deployment().at("error"), json("sequencer_not_configured"));
    const auto url = f.sequencer.url();
    ScopedEnvironment endpoint{"LIQUIDATION_SEQUENCER_RPC_URL", url.c_str()};
    LOGOS_ASSERT_EQ(f.module.deployment().at("status"), json("ok"));
}

LOGOS_TEST(a_preview_never_sends_and_asks_the_programs_only_with_a_payer) {
    Fixture f;
    auto request = f.liquidation();
    request.erase("feePayerId");
    auto preview = f.module.previewLiquidate(request);
    LOGOS_ASSERT_EQ(preview.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(preview.at("accepted"), json(false));
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("position_healthy"));
    LOGOS_ASSERT_EQ(preview.at("collateralSeized"), json("3000000000"));
    LOGOS_ASSERT_EQ(preview.at("reward"), json("150000000"));
    LOGOS_ASSERT(!preview.contains("plan") && !preview.contains("fee"));
    LOGOS_ASSERT(f.wallet().dry_runs.empty());

    f.wallet().dry_run_reply = dryRun("Position is not undercollateralized").dump();
    preview = f.module.previewLiquidate(f.liquidation());
    LOGOS_ASSERT_EQ(preview.at("fee").at("expected"), json("1400000"));
    LOGOS_ASSERT_EQ(preview.at("fee").at("maximum"), json("4000000"));
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("position_healthy"));
    LOGOS_ASSERT_EQ(f.wallet().dry_runs.size(), std::size_t{1});
    // The SDK's usual 20 seconds are too few on a slow network.
    LOGOS_ASSERT(f.wallet().send_timeout_ms >= 120000);

    // Without the wallet the amounts are still there, and the fee says it is not known.
    f.wallet().dry_run_reply = "";
    preview = f.module.previewBid(f.bid());
    LOGOS_ASSERT_EQ(preview.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(preview.at("feeError"), json("dry_run_failed"));
    LOGOS_ASSERT_EQ(preview.at("paid"), json("400000000"));

    // A run that failed for another reason than the programs' doesn't clear the module's refusals.
    auto failed = dryRun(nullptr);
    failed["success"] = false;
    failed["error"] = "the payer is short";
    f.wallet().dry_run_reply = failed.dump();
    preview = f.module.previewLiquidate(f.liquidation());
    LOGOS_ASSERT_EQ(preview.at("accepted"), json(false));
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("position_healthy"));
    LOGOS_ASSERT_EQ(preview.at("feeErrorMessage"), json("the payer is short"));
    LOGOS_ASSERT_EQ(f.module.liquidate(f.liquidation()).at("error"), json("dry_run_failed"));
    LOGOS_ASSERT(f.wallet().submissions.empty());
}

LOGOS_TEST(what_the_programs_refuse_is_never_sent) {
    Fixture f;
    f.wallet().dry_run_reply = dryRun("something the preview does not know").dump();
    const auto refused = f.module.placeBid(f.bid());
    LOGOS_ASSERT_EQ(refused.at("error"), json("refused"));
    LOGOS_ASSERT_EQ(refused.at("refusals").at(0).at("code"), json("refused_by_program"));
    LOGOS_ASSERT_EQ(refused.at("refusals").at(0).at("message"), json("something the preview does not know"));
    f.wallet().dry_run_reply = "";
    LOGOS_ASSERT_EQ(f.module.placeBid(f.bid()).at("error"), json("dry_run_failed"));
    LOGOS_ASSERT(f.wallet().submissions.empty());
}

LOGOS_TEST(change_to_an_account_of_another_token_is_refused_also_when_none_is_due) {
    Fixture f;
    auto request = f.bid();
    request["changeToId"] = CHANGE;
    f.wallet().base58_ids[CHANGE] = CHANGE_HEX;
    f.sequencer.accounts[CHANGE] = f.sequencer.accounts.at(fixture::BIDDER);
    LOGOS_ASSERT_EQ(f.module.previewBid(request).at("accepted"), json(true));
    // The programs let it through: nothing comes back now. A bid that lands first changes that.
    f.sequencer.accounts[CHANGE] = f.sequencer.accounts.at(fixture::REWARD);
    const auto preview = f.module.previewBid(request);
    LOGOS_ASSERT_EQ(preview.at("accepted"), json(false));
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("invalid_change_holding"));
    LOGOS_ASSERT_EQ(f.module.placeBid(request).at("error"), json("refused"));
    LOGOS_ASSERT(f.wallet().submissions.empty());
}

LOGOS_TEST(a_payer_that_cannot_cover_the_fee_is_told_before_sending) {
    Fixture f;
    f.wallet().balance = "1999999";
    auto refused = f.module.placeBid(f.bid());
    LOGOS_ASSERT_EQ(refused.at("error"), json("refused"));
    LOGOS_ASSERT_EQ(refused.at("refusals").at(0).at("code"), json("fee_payer_short"));
    f.wallet().balance = "900000";
    LOGOS_ASSERT_EQ(f.module.previewBid(f.bid()).at("accepted"), json(false));
    LOGOS_ASSERT(f.wallet().submissions.empty());
    for (const auto* enough : {"2000000", "10000000"}) {
        f.wallet().balance = enough;
        LOGOS_ASSERT_EQ(f.module.previewBid(f.bid()).at("accepted"), json(true));
    }
}

LOGOS_TEST(a_payer_whose_balance_is_unread_sends_nothing) {
    Fixture f;
    f.wallet().balance = "";
    LOGOS_ASSERT_EQ(f.module.previewBid(f.bid()).at("feeError"), json("fee_payer_unread"));
    LOGOS_ASSERT_EQ(f.module.placeBid(f.bid()).at("error"), json("fee_payer_unread"));
    LOGOS_ASSERT(f.wallet().submissions.empty());
}

LOGOS_TEST(holdings_that_cannot_be_read_are_an_error_and_not_missing) {
    Fixture f;
    const LogosMap asked{{"accountIds", {fixture::BIDDER_HEX, fixture::REWARD, fixture::PAYER}}};
    const auto read = f.module.tokenHoldings(asked);
    LOGOS_ASSERT_EQ(read.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(read.at("stablecoins").size(), std::size_t{1});
    LOGOS_ASSERT_EQ(read.at("stablecoins").at(0).at("id"), json(fixture::BIDDER));
    LOGOS_ASSERT_EQ(read.at("collateral").at(0).at("id"), json(fixture::REWARD));
    LOGOS_ASSERT_EQ(read.at("block"), json(2));
    LOGOS_ASSERT_EQ(f.module.tokenHoldings(LogosMap::object()).at("error"), json("bad_request"));
    ScopedEnvironment nowhere{"LIQUIDATION_SEQUENCER_RPC_URL", "http://127.0.0.1:1"};
    LOGOS_ASSERT_EQ(f.module.tokenHoldings(asked).at("error"), json("sequencer_unreachable"));
}

LOGOS_TEST(a_bid_is_signed_by_its_holding_and_needs_a_minimum) {
    Fixture f;
    auto request = f.bid();
    request.erase("minimumCollateral");
    LOGOS_ASSERT_EQ(f.module.placeBid(request).at("error"), json("minimum_missing"));

    const auto placed = f.module.placeBid(f.bid());
    LOGOS_ASSERT_EQ(placed.at("transactionId"), json(TX));
    LOGOS_ASSERT_EQ(placed.at("paid"), json("400000000"));
    const auto& sent = f.wallet().submissions.at(0);
    LOGOS_ASSERT_EQ(sent.root, 0u);
    LOGOS_ASSERT_EQ(sent.payer, std::string(fixture::PAYER_HEX));
    LOGOS_ASSERT_EQ(sent.accounts.size(), sent.programs.size());
    LOGOS_ASSERT_EQ(sent.accounts.size(), sent.grants.size());
    for (std::size_t i = 0; i < sent.grants.size(); ++i)
        LOGOS_ASSERT_EQ(static_cast<bool>(sent.grants[i]), sent.accounts[i] == fixture::BIDDER_HEX);
    // What was sent is what the wallet ran first.
    LOGOS_ASSERT(f.wallet().dry_runs.back().message == sent.message);
    LOGOS_ASSERT(f.wallet().send_timeout_ms >= 120000);
}

LOGOS_TEST(no_more_is_signed_for_than_the_fee_that_was_agreed_to) {
    Fixture f;
    const auto limit = [&] { return json::parse(f.wallet().submissions.back().fee_params); };
    // Without an agreement it is what the module's own run gave.
    LOGOS_ASSERT_EQ(f.module.placeBid(f.bid()).at("transactionId"), json(TX));
    LOGOS_ASSERT(limit() == json({{"max_fee", "4000000"}}));
    LOGOS_ASSERT(f.wallet().dry_runs.back().fee_params.empty());
    // The fee was lower when the user saw it. It is still enough.
    auto request = f.bid();
    request["agreed"] = {{"maximumFee", "3000000"}};
    LOGOS_ASSERT_EQ(f.module.placeBid(request).at("transactionId"), json(TX));
    LOGOS_ASSERT(limit() == json({{"max_fee", "3000000"}}));
    // Now the network would hold more than that.
    f.wallet().dry_run_reply = dryRun(nullptr, "3000001").dump();
    f.wallet().balance = "9000000";
    auto refused = f.module.placeBid(request);
    LOGOS_ASSERT_EQ(refused.at("status"), json("error"));
    LOGOS_ASSERT_EQ(refused.at("error"), json("fee_rose"));
    LOGOS_ASSERT_EQ(refused.at("accepted"), json(false));
    LOGOS_ASSERT_EQ(refused.at("fee").at("held"), json("3000001"));
    LOGOS_ASSERT_EQ(f.wallet().submissions.size(), std::size_t{2});
    for (const auto* bad : {"", "1.5", "-1", "0x10"}) {
        request["agreed"] = {{"maximumFee", bad}};
        LOGOS_ASSERT_EQ(f.module.placeBid(request).at("error"), json("bad_request"));
    }
    request["agreed"] = {{"unknown", "1"}};
    LOGOS_ASSERT_EQ(f.module.placeBid(request).at("error"), json("bad_request"));
    LOGOS_ASSERT_EQ(f.wallet().submissions.size(), std::size_t{2});
}

LOGOS_TEST(a_liquidation_that_changed_since_it_was_agreed_to_is_not_sent) {
    Fixture f;
    const auto shown = f.module.previewLiquidate(f.liquidation());
    LOGOS_ASSERT_EQ(shown.at("accepted"), json(true));
    const auto agreed = [&](const char* name, const json& value) {
        auto request = f.liquidation();
        request["agreed"] = {{"auctionId", shown.at("auctionId")}, {"reward", shown.at("reward")}};
        request["agreed"][name] = value;
        return f.module.liquidate(request);
    };
    for (const auto& changed : {agreed("reward", "150000001"), agreed("auctionId", fixture::HOUSE)}) {
        LOGOS_ASSERT_EQ(changed.at("error"), json("preview_changed"));
        LOGOS_ASSERT_EQ(changed.at("reward"), json("150000000"));
    }
    LOGOS_ASSERT(f.wallet().submissions.empty());
    LOGOS_ASSERT_EQ(agreed("reward", "150000000").at("transactionId"), json(TX));
    LOGOS_ASSERT_EQ(agreed("reward", "99999999").at("transactionId"), json(TX));
}

LOGOS_TEST(many_accounts_are_read_in_parts_and_none_is_mixed_up) {
    Fixture f;
    json ids = json::array();
    for (int i = 1; i <= 950; ++i) {
        auto id = std::to_string(i);
        ids.push_back(std::string(64 - id.size(), 'c') + id);
    }
    ids[0] = fixture::REWARD;
    ids[947] = fixture::BIDDER;
    const auto read = f.module.tokenHoldings({{"accountIds", ids}});
    LOGOS_ASSERT_EQ(read.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(read.at("stablecoins").size(), std::size_t{1});
    LOGOS_ASSERT_EQ(read.at("stablecoins").at(0).at("id"), json(fixture::BIDDER));
    LOGOS_ASSERT_EQ(read.at("collateral").at(0).at("id"), json(fixture::REWARD));
    LOGOS_ASSERT(read.at("unreadAccounts").empty());
}

std::string base64(const std::vector<unsigned char>& bytes) {
    constexpr char letters[] = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    std::string text;
    for (std::size_t i = 0; i < bytes.size(); i += 3) {
        unsigned group = 0;
        for (std::size_t j = 0; j < 3; ++j) group = group << 8 | (i + j < bytes.size() ? bytes[i + j] : 0);
        for (std::size_t j = 0; j < 4; ++j)
            text += i + j > bytes.size() ? '=' : letters[group >> (18 - 6 * j) & 63];
    }
    return text;
}

// More auctions than the list has room for, all of a position of this wallet.
LOGOS_TEST(the_wallets_own_auctions_are_never_left_out) {
    Fixture f;
    // The position it was opened for.
    f.wallet().inventory.push_back(
        {{"account_id", "6cf5a38f3a7b27c1d559f121a9cf3590393af9e49456f35685cf1b779779f82d"}, {"is_public", true}});
    // Another block, with the actors of 205 more auctions like the first one.
    std::vector<unsigned char> block(8 + 32 + 32 + 8, 0);
    block[0] = 3;
    std::fill(block.begin() + 8, block.begin() + 40, 2);
    std::fill(block.begin() + 40, block.begin() + 72, 3);
    const std::string program = fixture::PROGRAM_HEX;
    // In base58 32 bytes of which only the last ones differ from 0 are 1s and a short number.
    constexpr char digits[] = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    for (unsigned n = 1; n <= 205; ++n) {
        std::vector<unsigned char> actor(32, 0);
        actor[31] = static_cast<unsigned char>(n);
        block.insert(block.end(), actor.begin(), actor.end());
        for (std::size_t i = 0; i < 64; i += 2)
            block.push_back(static_cast<unsigned char>(std::stoul(program.substr(i, 2), nullptr, 16)));
        std::string id(31, '1');
        if (n >= 58) id += digits[n / 58];
        id += digits[n % 58];
        f.sequencer.accounts[id] = f.sequencer.accounts.at(fixture::AUCTION);
    }
    f.sequencer.blocks.push_back(base64(block));
    LOGOS_ASSERT_EQ(f.module.sync(LogosMap::object()).at("scannedTo"), json(3));
    // The first answer is kept when the network goes away before the one with the wallet's own.
    f.module.overview();
    {
        Fixture gone;
        gone.wallet().inventory = f.wallet().inventory;
        gone.sequencer.accounts = f.sequencer.accounts;
        gone.sequencer.blocks = f.sequencer.blocks;
        gone.module.sync(LogosMap::object());
        gone.wallet().on_list = [&] { gone.sequencer.down = true; };
        const auto view = gone.module.overview();
        LOGOS_ASSERT_EQ(view.at("status"), json("ok"));
        LOGOS_ASSERT_EQ(view.at("auctions").size(), std::size_t{200});
        LOGOS_ASSERT_EQ(view.at("auctionsLeftOut"), json(6));
        LOGOS_ASSERT(gone.sequencer.down);
    }
    // Once the list is known to be long, each overview reads it once.
    int served = f.sequencer.accounts_served;
    for (int again = 0; again < 4; ++again) {
        const auto view = f.module.overview();
        LOGOS_ASSERT_EQ(view.at("auctions").size(), std::size_t{206});
        LOGOS_ASSERT_EQ(view.at("auctionsLeftOut"), json(0));
        LOGOS_ASSERT(f.sequencer.accounts_served - served < 2 * 206);
        served = f.sequencer.accounts_served;
    }
    // Without the wallet the list has its limit.
    f.wallet().inventory = json::array();
    const auto view = f.module.overview();
    LOGOS_ASSERT_EQ(view.at("auctions").size(), std::size_t{200});
    LOGOS_ASSERT_EQ(view.at("auctionsLeftOut"), json(6));
}

LOGOS_TEST(nothing_is_sent_for_an_account_the_wallet_does_not_hold) {
    Fixture f;
    f.wallet().inventory = json::array({{{"account_id", fixture::PAYER_HEX}, {"is_public", true}}});
    LOGOS_ASSERT_EQ(f.module.placeBid(f.bid()).at("error"), json("account_not_in_wallet"));
    // Anyone may liquidate: only the payer signs.
    LOGOS_ASSERT_EQ(f.module.liquidate(f.liquidation()).at("transactionId"), json(TX));
    f.wallet().inventory = json::array();
    LOGOS_ASSERT_EQ(f.module.liquidate(f.liquidation()).at("error"), json("wallet_unavailable"));
    auto request = f.liquidation();
    request.erase("feePayerId");
    LOGOS_ASSERT_EQ(f.module.liquidate(request).at("error"), json("invalid_fee_payer"));
    LOGOS_ASSERT_EQ(f.wallet().submissions.size(), std::size_t{1});
}

LOGOS_TEST(a_running_auction_has_nothing_to_claim) {
    Fixture f;
    f.wallet().dry_run_reply = dryRun("this auction is still running").dump();
    const auto claim = f.module.claimCollateral(
        {{"auctionId", fixture::AUCTION}, {"toId", fixture::REWARD}, {"feePayerId", fixture::PAYER}});
    // Its owner is not in this wallet either, which is found first.
    LOGOS_ASSERT_EQ(claim.at("error"), json("account_not_in_wallet"));
    const auto preview = f.module.previewClaim({{"auctionId", fixture::AUCTION}, {"toId", fixture::REWARD}});
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("auction_running"));
}

LOGOS_TEST(the_price_is_kept_going_at_the_oracle_of_the_house) {
    constexpr char SOURCE[] = "FtqnBt9FQwdmrNj74YHDftevs5ZSQNBTitWR4w2pKECB";
    constexpr char OBSERVATIONS[] = "3MyYh9LwZ5hYz7fjASyatNTpLt62XZWWefZ8d4xT2Fxb";
    constexpr char ORACLE[] = "BGEodgYeK6XQQT1fETKYnt3z4aFbVMPka1yDJsn7ou8R";
    constexpr std::uint64_t WINDOW = 614'400'000, INTERVAL = WINDOW / 2048;
    Fixture f;
    const auto request = [](const char* step) {
        return LogosMap{{"step", step}, {"feePayerId", fixture::PAYER}};
    };
    LOGOS_ASSERT_EQ(f.module.previewUpdatePrice(request("record")).at("error"), json("price_window_missing"));
    ScopedEnvironment window{"LIQUIDATION_PRICE_WINDOW_MS", "614400000"};

    // The fixture's price is four minutes old by its clock, and has this source.
    const auto stored = f.sequencer.accounts.at(fixture::FEED).at("data").at("actor_states").at(ORACLE);
    const auto price = stored.get<std::vector<std::uint8_t>>();
    const std::vector<std::uint8_t> source(price.begin() + 89, price.begin() + 121);
    std::uint64_t published = 0;
    for (int byte = 7; byte >= 0; --byte) published = published << 8 | price.at(81 + byte);
    const auto now = published + 240'000;
    const auto put = [](std::vector<std::uint8_t>& bytes, std::uint64_t value, int size) {
        for (int byte = 0; byte < size; ++byte) bytes.push_back(static_cast<std::uint8_t>(value >> 8 * byte));
    };
    const auto store = [&](const char* id, const std::vector<std::uint8_t>& state) {
        f.sequencer.accounts[id] = {{"nonce", 0}, {"data", {{"actor_states", {{ORACLE, state}}}}}};
    };
    // The live tick: of a key, never updated, with nothing pending.
    std::vector<std::uint8_t> live{0, 1};
    live.insert(live.end(), source.begin(), source.end());
    put(live, 0, 4 + 8 + 1);
    store(SOURCE, live);
    const auto records = [&](const std::vector<std::uint64_t>& times) {
        std::vector<std::uint8_t> state{1};
        for (int id = 0; id < 2; ++id) state.insert(state.end(), source.begin(), source.end());
        put(state, WINDOW, 8);
        put(state, times.size(), 4);
        put(state, times.size(), 8);
        put(state, 0, 4);
        put(state, 2048, 4);
        for (std::size_t entry = 0; entry < 2048; ++entry) {
            put(state, entry < times.size() ? times[entry] : 0, 8);
            put(state, 0, 8);
        }
        store(OBSERVATIONS, state);
    };

    records({now - INTERVAL});
    auto preview = f.module.previewUpdatePrice({{"step", "record"}});
    LOGOS_ASSERT_EQ(preview.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(preview.at("accepted"), json(true));
    LOGOS_ASSERT_EQ(preview.at("records"), json("1"));
    LOGOS_ASSERT_EQ(preview.at("intervalMilliseconds"), json("300000"));
    LOGOS_ASSERT_EQ(preview.at("publishedAt"), json(std::to_string(published)));
    LOGOS_ASSERT_EQ(preview.at("priceFeedId"), json(fixture::FEED));
    LOGOS_ASSERT_EQ(preview.at("priceSourceId"), json(SOURCE));
    LOGOS_ASSERT(preview.at("sourceUpdatedAt").is_null());
    LOGOS_ASSERT(!preview.contains("plan") && f.wallet().dry_runs.empty());

    const auto sent = f.module.updatePrice(request("record"));
    LOGOS_ASSERT_EQ(sent.at("transactionId"), json(TX));
    // Three accounts, none of which signs; only the payer does.
    const auto recorded = f.wallet().submissions.back();
    LOGOS_ASSERT_EQ(recorded.accounts.size(), std::size_t{3});
    LOGOS_ASSERT(recorded.grants == std::vector<bool>(3, false));
    LOGOS_ASSERT_EQ(recorded.payer, std::string(fixture::PAYER_HEX));

    // The program takes this one and does nothing. So the wallet's run finds no fault, and it isn't sent.
    const auto idle = f.module.updatePrice(request("publish"));
    LOGOS_ASSERT_EQ(idle.at("error"), json("refused"));
    LOGOS_ASSERT_EQ(idle.at("refusals").at(0).at("code"), json("too_few_records"));
    records({now - INTERVAL, now - 1});
    LOGOS_ASSERT_EQ(f.module.updatePrice(request("record")).at("refusals").at(0).at("code"),
                    json("recorded_already"));
    LOGOS_ASSERT_EQ(f.wallet().submissions.size(), std::size_t{1});
    const auto publication = f.module.updatePrice(request("publish"));
    LOGOS_ASSERT_EQ(publication.at("transactionId"), json(TX));
    LOGOS_ASSERT_EQ(f.wallet().submissions.back().accounts.size(), std::size_t{4});

    LOGOS_ASSERT_EQ(f.module.updatePrice(request("forget")).at("error"), json("bad_request"));
    LOGOS_ASSERT_EQ(f.module.updatePrice({{"step", "record"}}).at("error"), json("invalid_fee_payer"));
    LOGOS_ASSERT_EQ(f.module.updatePrice("record").at("error"), json("bad_request"));
    {
        ScopedEnvironment source_program{"LIQUIDATION_PRICE_SOURCE_PROGRAM_ID", "nonsense"};
        LOGOS_ASSERT_EQ(f.module.updatePrice(request("record")).at("error"), json("invalid_account_id"));
    }
    ScopedEnvironment other{"LIQUIDATION_PRICE_WINDOW_MS", "614400001"};
    // What the request says of it doesn't count.
    auto forged = request("record");
    forged["priceWindow"] = "614400000";
    LOGOS_ASSERT_EQ(f.module.updatePrice(forged).at("error"), json("price_window_differs"));
    ScopedEnvironment bad{"LIQUIDATION_PRICE_WINDOW_MS", "a week"};
    LOGOS_ASSERT_EQ(f.module.updatePrice(request("record")).at("error"), json("invalid_price_window"));
}

LOGOS_TEST(an_answer_that_never_came_is_not_a_failure) {
    Fixture f;
    const auto answered = [&](const std::string& error) {
        f.wallet().reply = json{{"success", false}, {"error", error}}.dump();
        return f.module.placeBid(f.bid());
    };
    // Known to come before it was sent.
    for (const auto* before : {"send_generic_public_transaction: invalid payer_account_id_hex",
                               "wallet_ffi_resolve_public_account: invalid account_id_hex",
                               "send_generic_public_transaction: wallet FFI error 11"}) {
        const auto failed = answered(before);
        LOGOS_ASSERT_EQ(failed.at("error"), json("wallet_submission_failed"));
        LOGOS_ASSERT_EQ(failed.at("reason"), json(before));
    }
    // Network and others, or words nobody can place: the sequencer may have taken it.
    for (const auto* after : {"wallet FFI error 8", "wallet FFI error 7", "wallet FFI error 99", "wallet FFI error 1234",
                              "wallet FFI error ", "timed out", ""})
        LOGOS_ASSERT_EQ(answered(after).at("error"), json("submission_unknown"));
    for (const auto* garbled : {"", "{}", "[]", R"({"success":true})", R"({"success":"no"})"}) {
        f.wallet().reply = garbled;
        LOGOS_ASSERT_EQ(f.module.placeBid(f.bid()).at("error"), json("submission_unknown"));
    }
}

LOGOS_TEST(a_refusal_at_submission_names_its_reason) {
    Fixture f;
    // The sequencer's own check of the payer, after the module's found enough.
    f.wallet().reply = R"({"success":false,"error":"wallet FFI error 21"})";
    auto refused = f.module.placeBid(f.bid());
    LOGOS_ASSERT_EQ(refused.at("error"), json("refused"));
    LOGOS_ASSERT_EQ(refused.at("refusals").at(0).at("code"), json("fee_payer_short"));
    // The sequencer had it then, and only the sequencer says that it didn't take it.
    LOGOS_ASSERT_EQ(refused.at("handedOver"), json(true));
    f.wallet().reply = R"({"success":false,"error":"wallet FFI error 12"})";
    LOGOS_ASSERT(!f.module.placeBid(f.bid()).contains("handedOver"));
    // The wallet's own last run fails: something changed since the first.
    f.wallet().reply = R"({"success":false,"error":"wallet FFI error 26"})";
    refused = f.module.placeBid(f.bid());
    LOGOS_ASSERT_EQ(refused.at("error"), json("refused"));
    LOGOS_ASSERT_EQ(refused.at("accepted"), json(false));
    LOGOS_ASSERT_EQ(refused.at("refusals").at(0).at("code"), json("refused_by_program"));
    LOGOS_ASSERT(!refused.contains("transactionId"));
}

LOGOS_TEST(a_transaction_is_followed_by_its_receipt_and_its_signers_nonces) {
    Fixture f;
    const LogosMap sent{{"transactionId", TX}};
    LOGOS_ASSERT_EQ(f.module.transactionStatus(sent).at("transactionStatus"), json("pending"));
    f.sequencer.receipt = {{"success", false}, {"fee", {{"fee_base", 1200}, {"tip", 34}}}};
    const auto reverted = f.module.transactionStatus(sent);
    LOGOS_ASSERT_EQ(reverted.at("transactionStatus"), json("reverted"));
    LOGOS_ASSERT_EQ(reverted.at("feePaid"), json("1234"));
    LOGOS_ASSERT_EQ(f.module.transactionStatus({{"transactionId", "x"}}).at("error"), json("invalid_transaction_id"));

    // By the names they were asked for, with a height that is never 0.
    const auto read = f.module.accountNonces({{"accountIds", {fixture::PAYER, fixture::BIDDER_HEX}}});
    LOGOS_ASSERT_EQ(read.at("nonces").size(), std::size_t{2});
    LOGOS_ASSERT_EQ(read.at("nonces").at(fixture::PAYER), json("0"));
    LOGOS_ASSERT_EQ(read.at("block"), json(2));
    LOGOS_ASSERT_EQ(f.module.accountNonces({{"accountIds", {"?"}}}).at("error"), json("invalid_account_id"));
    LOGOS_ASSERT_EQ(f.module.accountNonces(LogosMap::object()).at("error"), json("bad_request"));
    ScopedEnvironment nowhere{"LIQUIDATION_SEQUENCER_RPC_URL", "http://127.0.0.1:1"};
    LOGOS_ASSERT_EQ(f.module.accountNonces({{"accountIds", {fixture::PAYER}}}).at("error"), json("sequencer_unreachable"));
    LOGOS_ASSERT_EQ(f.module.transactionStatus(sent).at("error"), json("sequencer_unreachable"));
}

// The same deployment, but the node names another program for its tokens.
void withAnotherTokenProgram(Fixture& f) {
    const auto text = [](const std::string& hex) {
        std::string bytes;
        for (std::size_t at = 0; at < hex.size(); at += 2)
            bytes += (at == 0 ? "" : ",") + std::to_string(std::stoi(hex.substr(at, 2), nullptr, 16));
        return bytes;
    };
    std::string accounts = f.sequencer.accounts.dump();
    for (const auto& [from, to] : {std::pair<std::string, std::string>{fixture::TOKEN, OTHER_PROGRAM},
                                   {text(fixture::TOKEN_HEX), text(std::string(64, '2'))}}) {
        LOGOS_ASSERT(accounts.find(from) != std::string::npos);
        for (auto at = accounts.find(from); at != std::string::npos; at = accounts.find(from, at + to.size()))
            accounts.replace(at, from.size(), to);
    }
    f.sequencer.accounts = json::parse(accounts);
}

LOGOS_TEST(a_known_deployment_does_not_use_a_program_nobody_knows) {
    Fixture f;
    withAnotherTokenProgram(f);
    LOGOS_ASSERT_EQ(f.module.previewBid(f.bid()).at("error"), json("program_not_known"));
    LOGOS_ASSERT_EQ(f.module.placeBid(f.bid()).at("error"), json("program_not_known"));
    LOGOS_ASSERT(f.wallet().submissions.empty() && f.wallet().dry_runs.empty());
    const auto listed = std::string(OTHER_PROGRAM) + "=" + std::string(64, '7');
    {
        ScopedEnvironment images{"LIQUIDATION_PROGRAM_IMAGES", listed.c_str()};
        LOGOS_ASSERT_EQ(f.module.previewBid(f.bid()).at("accepted"), json(true));
    }

    // To run it here, its code isn't even read.
    PrivateFixture p;
    withAnotherTokenProgram(p);
    LOGOS_ASSERT_EQ(p.module.previewBid(p.privateBid()).at("error"), json("program_not_known"));
    LOGOS_ASSERT_EQ(p.module.placeBid(p.privateBid()).at("error"), json("program_not_known"));
    LOGOS_ASSERT(p.sequencer.asked.count(OTHER_PROGRAM) == 0);
    LOGOS_ASSERT(p.wallet().submissions.empty() && p.wallet().dry_runs.empty());
}

LOGOS_TEST(a_private_bid_is_proven_here_and_names_no_public_payer) {
    PrivateFixture f;
    const auto shown = f.module.previewBid(f.privateBid());
    LOGOS_ASSERT_EQ(shown.at("accepted"), json(true));
    LOGOS_ASSERT_EQ(shown.at("fee").at("expected"), json("500000"));
    LOGOS_ASSERT_EQ(shown.at("fee").at("held"), json("900000"));
    LOGOS_ASSERT_EQ(shown.at("fee").at("maximum"), json("1800000"));
    // The wallet doesn't keep to it, and the app has to say so.
    LOGOS_ASSERT_EQ(shown.at("fee").at("enforced"), json(false));
    LOGOS_ASSERT(f.wallet().submissions.empty());

    const auto placed = f.module.placeBid(f.privateBid());
    LOGOS_ASSERT_EQ(placed.at("status"), json("ok"));
    LOGOS_ASSERT(!placed.contains("transactionId"));
    const LogosMap proof{{"proofId", placed.at("proofId")}};
    LOGOS_ASSERT_EQ(f.module.proofStatus(proof).at("state"), json("proving"));

    const auto& sent = f.wallet().submissions.at(0);
    LOGOS_ASSERT(json::parse(sent.fee_params) == json({{"payer", fixture::BIDDER_HEX}, {"payer_is_public", false}}));
    LOGOS_ASSERT_EQ(sent.accounts.size(), sent.programs.size());
    for (const auto& [id, kind] : f.sentKinds())
        LOGOS_ASSERT_EQ(kind, std::string(id == fixture::BIDDER_HEX ? "private_owned" : "public_no_sign"));
    // The programs it runs, each once, the first of them the auction's.
    LOGOS_ASSERT_EQ(f.wallet().program_kinds.size(), std::size_t{3});
    LOGOS_ASSERT_EQ(json::parse(f.wallet().program_kinds.at(0)).at("account_id"), json(fixture::PROGRAM_HEX));
    for (const auto size : f.wallet().program_sizes) LOGOS_ASSERT(size > 88);

    // The wallet answers nothing else meanwhile, so it isn't asked, but the chain is still read.
    f.wallet().on_list = [] { throw std::runtime_error("the wallet is busy"); };
    LOGOS_ASSERT_EQ(f.module.placeBid(f.privateBid()).at("error"), json("wallet_busy"));
    LOGOS_ASSERT_EQ(f.module.previewBid(f.bid()).at("error"), json("wallet_busy"));
    LOGOS_ASSERT_EQ(f.module.privateHoldings().at("error"), json("wallet_busy"));
    LOGOS_ASSERT_EQ(f.module.sync(LogosMap::object()).at("status"), json("ok"));
    LOGOS_ASSERT_EQ(f.module.overview().at("status"), json("ok"));
    LOGOS_ASSERT_EQ(f.module.deployment().at("status"), json("ok"));
    LOGOS_ASSERT_EQ(f.module.tokenHoldings({{"accountIds", {fixture::REWARD}}}).at("status"), json("ok"));
    LOGOS_ASSERT_EQ(f.module.tokenHoldings({{"accountIds", {fixture::BIDDER}}}).at("error"), json("wallet_busy"));
    LOGOS_ASSERT_EQ(f.wallet().submissions.size(), std::size_t{1});
    f.wallet().on_list = nullptr;

    f.answer(json{{"success", true}, {"tx_hash", TX}}.dump());
    const auto done = f.module.proofStatus(proof);
    LOGOS_ASSERT_EQ(done.at("state"), json("sent"));
    LOGOS_ASSERT_EQ(done.at("transactionId"), json(TX));
    LOGOS_ASSERT_EQ(f.module.previewBid(f.privateBid()).at("accepted"), json(true));
    // Nobody but the wallet was asked about the private account: that would tell whose it is.
    LOGOS_ASSERT(f.sequencer.asked.count(fixture::BIDDER) == 0);
    LOGOS_ASSERT(f.sequencer.asked.count(CHANGE) == 1);
}

LOGOS_TEST(a_proof_that_was_not_sent_says_why_and_one_from_before_a_restart_is_unknown) {
    PrivateFixture f;
    const auto failed = [&](const std::string& text) {
        const auto placed = f.module.placeBid(f.privateBid());
        LOGOS_ASSERT_EQ(placed.at("status"), json("ok"));
        f.answer(text);
        return f.module.proofStatus({{"proofId", placed.at("proofId")}});
    };
    const std::pair<const char*, const char*> known[] = {
        {"send_generic_private_transaction_with_accounts: wallet FFI error 26", "would_revert"},
        {"send_generic_private_transaction_with_accounts: wallet FFI error 21", "fee_payer_short"},
        {"send_generic_private_transaction_with_accounts: wallet FFI error 12", "fee_payer_short"},
        {"send_generic_private_transaction: accounts_json[0] needs a \"kind\"", "wallet_submission_failed"},
        // The sequencer may have it.
        {"send_generic_private_transaction_with_accounts: wallet FFI error 8", "submission_unknown"},
        {"send_generic_private_transaction_with_accounts: wallet FFI error 99", "submission_unknown"},
        {"", "submission_unknown"}};
    for (const auto& [reason, code] : known) {
        const auto status = failed(error(reason).dump());
        LOGOS_ASSERT_EQ(status.at("status"), json("error"));
        LOGOS_ASSERT_EQ(status.at("state"), json("failed"));
        LOGOS_ASSERT_EQ(status.at("error"), json(code));
        // Only after the sequencer's own answer does it have the signed transaction.
        LOGOS_ASSERT_EQ(status.contains("handedOver"), std::string(reason).find("error 21") != std::string::npos);
    }
    LOGOS_ASSERT_EQ(failed("").at("error"), json("submission_unknown"));
    LOGOS_ASSERT_EQ(f.module.proofStatus({{"proofId", "1-1"}}).at("error"), json("proof_not_found"));
    LOGOS_ASSERT_EQ(f.module.proofStatus(LogosMap::object()).at("error"), json("bad_request"));
}

// A transaction changed the account a moment ago, and the wallet hasn't read that block yet. Without
// the blocks there is no trial run and no proof.
LOGOS_TEST(a_private_bid_runs_with_the_state_on_the_network_or_not_at_all) {
    PrivateFixture f;
    f.wallet().on_chain = f.wallet().private_accounts;
    f.wallet().private_accounts[fixture::BIDDER_HEX]["actor_states"] = json::array();
    f.wallet().away = true;
    LOGOS_ASSERT_EQ(f.module.previewBid(f.privateBid()).at("error"), json("private_sync_failed"));
    LOGOS_ASSERT_EQ(f.module.placeBid(f.privateBid()).at("error"), json("private_sync_failed"));
    LOGOS_ASSERT(f.wallet().dry_runs.empty() && f.wallet().submissions.empty());
    f.wallet().away = false;
    LOGOS_ASSERT(f.module.placeBid(f.privateBid()).contains("proofId"));
    LOGOS_ASSERT_EQ(f.wallet().submissions.size(), std::size_t{1});
}

// 100 blocks with proofs in them are more than the network gives in one answer.
LOGOS_TEST(a_node_that_refuses_many_blocks_at_once_is_read_in_small_steps) {
    PrivateFixture f;
    auto& wallet = f.wallet();
    wallet.on_chain = wallet.private_accounts;
    wallet.private_accounts[fixture::BIDDER_HEX]["actor_states"] = json::array();
    wallet.height = 100;
    wallet.most_blocks = 7;
    LOGOS_ASSERT_EQ(f.module.previewBid(f.privateBid()).at("accepted"), json(true));
    LOGOS_ASSERT_EQ(wallet.synced, 100);
    // One refusal, then 15 steps.
    LOGOS_ASSERT_EQ(wallet.syncs, 16);
    // Not even that few: said, and not tried for ever.
    wallet.synced = wallet.syncs = 0;
    wallet.most_blocks = 3;
    LOGOS_ASSERT_EQ(f.module.placeBid(f.privateBid()).at("error"), json("private_sync_failed"));
    LOGOS_ASSERT_EQ(wallet.syncs, 2);
    LOGOS_ASSERT(wallet.submissions.empty());
}

LOGOS_TEST(what_a_private_account_cannot_do_is_refused_before_a_proof) {
    PrivateFixture f;
    const auto bid = [&](const char* key, const json& value) {
        auto request = f.privateBid();
        request[key] = value;
        return f.module.previewBid(request).at("error");
    };
    // Its fee payer would name the bidder.
    LOGOS_ASSERT_EQ(bid("feePayerId", fixture::PAYER), json("private_payer_missing"));
    LOGOS_ASSERT_EQ(bid("collateralToId", fixture::BIDDER), json("holding_must_be_public"));
    LOGOS_ASSERT_EQ(bid("changeToId", fixture::BIDDER_HEX), json("holding_must_be_public"));
    auto request = f.privateBid();
    request.erase("changeToId");
    LOGOS_ASSERT_EQ(f.module.previewBid(request).at("error"), json("change_holding_missing"));
    request = f.liquidation();
    request["feePayerId"] = fixture::BIDDER;
    LOGOS_ASSERT_EQ(f.module.previewLiquidate(request).at("error"), json("private_payer_not_possible"));
    request = f.liquidation();
    request["rewardToId"] = fixture::BIDDER;
    LOGOS_ASSERT_EQ(f.module.liquidate(request).at("error"), json("holding_must_be_public"));
    LOGOS_ASSERT(f.wallet().submissions.empty() && f.wallet().dry_runs.empty());

    // The node serves a program and the header that fits it. It isn't the one that is known.
    {
        const auto other = std::string(fixture::PROGRAM) + "=" + std::string(64, '7');
        ScopedEnvironment pinned{"LIQUIDATION_PROGRAM_IMAGES", other.c_str()};
        LOGOS_ASSERT_EQ(f.module.placeBid(f.privateBid()).at("error"), json("program_not_the_pinned_one"));
        // The clock too, which has a known image on the networks this module knows.
        const auto no_clock = IMAGES.substr(0, IMAGES.rfind(CLOCK_PROGRAM));
        ScopedEnvironment unlisted{"LIQUIDATION_PROGRAM_IMAGES", no_clock.c_str()};
        LOGOS_ASSERT_EQ(f.module.placeBid(f.privateBid()).at("error"), json("clock_not_known"));
        LOGOS_ASSERT_EQ(f.module.previewBid(f.privateBid()).at("error"), json("clock_not_known"));
        ScopedEnvironment mistyped{"LIQUIDATION_PROGRAM_IMAGES", "nonsense"};
        LOGOS_ASSERT_EQ(f.module.placeBid(f.privateBid()).at("error"), json("invalid_program_images"));
        LOGOS_ASSERT(f.wallet().submissions.empty() && f.wallet().dry_runs.empty());
    }

    // The wallet's own words for a private payer: no reason, or no money.
    f.wallet().dry_run_reply = error("x: wallet FFI error 26").dump();
    auto refused = f.module.placeBid(f.privateBid());
    LOGOS_ASSERT_EQ(refused.at("error"), json("refused"));
    LOGOS_ASSERT_EQ(refused.at("refusals").at(0).at("code"), json("refused_by_program"));
    f.wallet().dry_run_reply = error("x: wallet FFI error 12").dump();
    LOGOS_ASSERT_EQ(f.module.placeBid(f.privateBid()).at("refusals").at(0).at("code"), json("fee_payer_short"));
    f.wallet().dry_run_reply = privateRun("900001").dump();
    LOGOS_ASSERT_EQ(f.module.placeBid(f.privateBid()).at("refusals").at(0).at("code"), json("fee_payer_short"));
    // More than twice what was held when it was agreed to.
    f.wallet().private_balance = "99999999";
    f.wallet().dry_run_reply = privateRun("1800001").dump();
    request = f.privateBid();
    request["agreed"] = {{"maximumFee", "1800000"}};
    LOGOS_ASSERT_EQ(f.module.placeBid(request).at("error"), json("fee_rose"));
    // A program that isn't what its header says is never run.
    auto& part = f.sequencer.accounts["CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8"]["data"]["actor_states"][LOADER];
    part[30] = 1;
    PrivateFixture other;
    other.sequencer.accounts = f.sequencer.accounts;
    LOGOS_ASSERT_EQ(other.module.placeBid(other.privateBid()).at("error"), json("program_binary_mismatch"));
    LOGOS_ASSERT(f.wallet().submissions.empty() && other.wallet().submissions.empty());
}

LOGOS_TEST(a_space_around_an_id_does_not_make_a_private_account_a_public_one) {
    PrivateFixture f;
    for (const std::string id : {" " + std::string(fixture::BIDDER), std::string(fixture::BIDDER) + "\t\n",
                                 std::string(fixture::BIDDER_HEX) + " ", "\u00a0" + std::string(fixture::BIDDER),
                                 std::string(fixture::BIDDER) + "\u2003", std::string(fixture::BIDDER) + "\v"}) {
        auto request = f.privateBid();
        request["bidderId"] = id;
        request["feePayerId"] = id;
        f.module.previewBid(request);
        request.erase("feePayerId");
        f.module.previewBid(request);
        f.module.tokenHoldings({{"accountIds", {id}}});
        f.module.accountNonces({{"accountIds", {id}}});
    }
    LOGOS_ASSERT(f.sequencer.asked.count(fixture::BIDDER) == 0);
    auto request = f.privateBid();
    request["bidderId"] = " " + std::string(fixture::BIDDER) + " ";
    LOGOS_ASSERT_EQ(f.module.previewBid(request).at("accepted"), json(true));
}

LOGOS_TEST(a_closed_wallet_does_not_make_a_private_account_a_public_one) {
    PrivateFixture f;
    std::string folder = (std::filesystem::temp_directory_path() / "liquidation-XXXXXX").string();
    LOGOS_ASSERT(mkdtemp(folder.data()) != nullptr);
    f.module._logosCoreSetContext_("", "test", folder);
    const auto inventory = std::exchange(f.wallet().inventory, json::array());
    f.wallet().sequencer = "";
    LOGOS_ASSERT_EQ(f.module.privateHoldings().at("error"), json("sequencer_unknown"));
    f.wallet().inventory = inventory;
    f.wallet().sequencer = f.sequencer.url();
    LOGOS_ASSERT_EQ(f.module.accountNonces({{"accountIds", {fixture::BIDDER}}}).at("status"), json("ok"));
    f.wallet().inventory = json::array();
    // It was private when it was last heard of. Nobody asks the network about it.
    f.module.accountNonces({{"accountIds", {fixture::BIDDER}}});
    f.module.previewBid(f.privateBid());
    f.module.tokenHoldings({{"accountIds", {fixture::BIDDER}}});
    LOGOS_ASSERT(f.sequencer.asked.count(fixture::BIDDER) == 0);
    std::filesystem::remove_all(folder);
}

LOGOS_TEST(a_closed_wallet_says_nothing_about_an_account_never_seen) {
    PrivateFixture f;
    std::string folder = (std::filesystem::temp_directory_path() / "liquidation-XXXXXX").string();
    LOGOS_ASSERT(mkdtemp(folder.data()) != nullptr);
    f.module._logosCoreSetContext_("", "test", folder);
    const auto inventory = std::exchange(f.wallet().inventory, json::array());
    LOGOS_ASSERT_EQ(f.module.previewBid(f.privateBid()).at("error"), json("wallet_unavailable"));
    LOGOS_ASSERT_EQ(f.module.accountNonces({{"accountIds", {fixture::BIDDER}}}).at("error"), json("wallet_unavailable"));
    LOGOS_ASSERT_EQ(f.module.tokenHoldings({{"accountIds", {fixture::BIDDER}}}).at("error"), json("wallet_unavailable"));
    LOGOS_ASSERT_EQ(f.module.tokenHoldings({{"accountIds", json::array()}}).at("status"), json("ok"));
    // Another wallet doesn't know it either, but whoever asks says that it is private.
    f.wallet().inventory = json::array({{{"account_id", fixture::PAYER_HEX}, {"is_public", true}}});
    const LogosMap told{{"accountIds", {fixture::BIDDER}}, {"privateIds", {fixture::BIDDER}}};
    LOGOS_ASSERT_EQ(f.module.accountNonces(told).at("error"), json("account_not_in_wallet"));
    LOGOS_ASSERT(f.sequencer.asked.count(fixture::BIDDER) == 0);
    f.wallet().inventory = inventory;
    const auto read = f.module.accountNonces({{"accountIds", {fixture::PAYER, fixture::BIDDER}}});
    LOGOS_ASSERT(read.at("privateIds") == json::array({fixture::BIDDER}));
    LOGOS_ASSERT_EQ(f.module.accountNonces(told).at("status"), json("ok"));
    std::filesystem::remove_all(folder);
}

LOGOS_TEST(a_request_that_comes_in_while_the_wallet_answers_does_not_hang) {
    Fixture f;
    bool nested = false;
    f.wallet().on_base58 = [&] {
        nested = true;
        LOGOS_ASSERT_EQ(f.module.previewLiquidate(f.liquidation()).at("status"), json("ok"));
    };
    LOGOS_ASSERT_EQ(f.module.previewLiquidate(f.liquidation()).at("status"), json("ok"));
    LOGOS_ASSERT(nested);
}

LOGOS_TEST(a_private_payer_without_money_is_told_so) {
    PrivateFixture f;
    // LEZ 0.4.1's one number for every private run that fails.
    f.wallet().dry_run_reply = error("send_generic_private_transaction_with_accounts: wallet FFI error 99").dump();
    auto preview = f.module.previewBid(f.privateBid());
    LOGOS_ASSERT_EQ(preview.at("feeError"), json("dry_run_failed"));
    // The module's own reason stands alone, without the number.
    auto too_much = f.privateBid();
    too_much["pay"] = "340282366920938463463374607431768211455";
    preview = f.module.previewBid(too_much);
    LOGOS_ASSERT_EQ(preview.at("feeError"), json(""));
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("insufficient_balance"));
    f.wallet().private_balance = "0";
    preview = f.module.previewBid(f.privateBid());
    LOGOS_ASSERT_EQ(preview.at("accepted"), json(false));
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("fee_payer_short"));
}

LOGOS_TEST(a_claim_to_a_private_account_is_public_but_for_the_account) {
    PrivateFixture f;
    f.wallet().balance = "4000000";
    f.makePrivate(fixture::REWARD, fixture::REWARD_HEX);
    // Made able to hold the collateral a moment ago: every claim below needs that, the first one too.
    const auto ready = f.wallet().private_accounts;
    const auto behind = [&] {
        f.wallet().on_chain = ready;
        f.wallet().private_accounts[fixture::REWARD_HEX]["actor_states"] = json::array();
    };
    behind();
    f.wallet().without_holding = error("send_generic_private_transaction_with_accounts: wallet FFI error 99").dump();
    f.wallet().dry_run_reply = dryRun(nullptr).dump();
    const LogosMap request{{"auctionId", fixture::AUCTION}, {"toId", fixture::REWARD}, {"feePayerId", fixture::PAYER}};
    const auto first = f.module.previewClaim(request);
    LOGOS_ASSERT_EQ(first.at("refusals"), json::array());
    LOGOS_ASSERT_EQ(first.at("ownerId"), json(OWNER));
    LOGOS_ASSERT_EQ(f.module.claimCollateral(request).at("error"), json("account_not_in_wallet"));
    f.wallet().inventory.push_back({{"account_id", OWNER_HEX}, {"is_public", true}});
    // Enough for the fee now, but not for what it can become while this is proven.
    f.wallet().balance = "3999999";
    LOGOS_ASSERT_EQ(f.module.claimCollateral(request).at("refusals").at(0).at("code"), json("fee_payer_short"));
    LOGOS_ASSERT(f.wallet().submissions.empty());
    f.wallet().balance = "4000000";
    behind();
    const auto claimed = f.module.claimCollateral(request);
    LOGOS_ASSERT_EQ(claimed.at("status"), json("ok"));
    LOGOS_ASSERT(claimed.contains("proofId"));
    const auto kinds = f.sentKinds();
    LOGOS_ASSERT_EQ(kinds.at(OWNER_HEX), std::string("public"));
    LOGOS_ASSERT_EQ(kinds.at(fixture::REWARD_HEX), std::string("private_owned"));
    // The payer has no other part, and signs under the native token's program.
    LOGOS_ASSERT_EQ(kinds.at(fixture::PAYER_HEX), std::string("public"));
    LOGOS_ASSERT_EQ(f.wallet().submissions.back().programs.back(), std::string(64, '0'));
    LOGOS_ASSERT(json::parse(f.wallet().submissions.back().fee_params)
                 == json({{"payer", fixture::PAYER_HEX}, {"payer_is_public", true}, {"max_fee", "4000000"}}));
    LOGOS_ASSERT(f.sequencer.asked.count(fixture::REWARD) == 0);
    auto paid_privately = request;
    paid_privately["feePayerId"] = fixture::BIDDER;
    f.answer("");
    // An owner who pays is named twice: for the claim, and for the money that pays the fee.
    auto paid_by_owner = request;
    paid_by_owner["feePayerId"] = OWNER_HEX;
    LOGOS_ASSERT(f.module.claimCollateral(paid_by_owner).contains("proofId"));
    const auto& sent = f.wallet().submissions.back();
    LOGOS_ASSERT_EQ(sent.programs.back(), std::string(64, '0'));
    LOGOS_ASSERT_EQ(json::parse(sent.accounts.back()).at("account_id"), json(OWNER_HEX));
    std::size_t named = 0;
    for (const auto& account : sent.accounts) {
        const auto described = json::parse(account);
        if (described.at("account_id") != OWNER_HEX) continue;
        ++named;
        LOGOS_ASSERT_EQ(described.at("kind"), json("public"));
    }
    LOGOS_ASSERT_EQ(named, std::size_t{2});
    f.answer("");
    LOGOS_ASSERT_EQ(f.module.previewClaim(paid_privately).at("error"), json("private_payer_not_possible"));
}

LOGOS_TEST(a_send_answered_too_late_may_have_gone_out) {
    Fixture f;
    f.wallet().late = true;
    LOGOS_ASSERT_EQ(f.module.liquidate(f.liquidation()).at("error"), json("submission_unknown"));
    LOGOS_ASSERT_EQ(f.module.placeBid(f.bid()).at("error"), json("submission_unknown"));
    PrivateFixture owner;
    owner.wallet().dry_run_reply = dryRun(nullptr).dump();
    owner.wallet().inventory.push_back({{"account_id", OWNER_HEX}, {"is_public", true}});
    owner.wallet().late = true;
    const LogosMap claim{{"auctionId", fixture::AUCTION}, {"toId", fixture::REWARD}, {"feePayerId", fixture::PAYER}};
    LOGOS_ASSERT_EQ(owner.module.claimCollateral(claim).at("error"), json("submission_unknown"));
}

LOGOS_TEST(a_private_account_is_prepared_and_filled) {
    PrivateFixture f;
    f.wallet().balance = "4000000";
    const auto held = f.module.privateHoldings();
    LOGOS_ASSERT_EQ(held.at("status"), json("ok"));
    LOGOS_ASSERT_EQ(held.at("accounts").size(), std::size_t{1});
    const auto& row = held.at("accounts").at(0);
    LOGOS_ASSERT_EQ(row.at("id"), json(fixture::BIDDER));
    LOGOS_ASSERT(!row.at("stablecoins").is_null() && row.at("collateral").is_null());
    LOGOS_ASSERT_EQ(row.at("native"), json("0"));
    LOGOS_ASSERT_EQ(f.wallet().synced, std::int64_t{7});

    f.wallet().dry_run_reply = dryRun(nullptr).dump();
    LogosMap prepare{{"accountId", fixture::BIDDER}, {"asset", "collateral"}, {"feePayerId", fixture::PAYER}};
    auto preview = f.module.previewPrepareHolding(prepare);
    LOGOS_ASSERT_EQ(preview.at("status"), json("ok"));
    // It holds stablecoins already. The program doesn't mind when it is the same token.
    LOGOS_ASSERT_EQ(preview.at("refusals").at(0).at("code"), json("holding_exists"));
    const auto again = f.module.prepareHolding(prepare);
    LOGOS_ASSERT_EQ(again.at("error"), json("refused"));
    LOGOS_ASSERT_EQ(again.at("refusals").at(0).at("code"), json("holding_exists"));
    prepare["asset"] = "native";
    LOGOS_ASSERT_EQ(f.module.previewPrepareHolding(prepare).at("error"), json("bad_request"));

    f.wallet().dry_run_reply = dryRun(nullptr).dump();
    f.wallet().inventory.push_back({{"account_id", CHANGE_HEX}, {"is_public", true}});
    const LogosMap fill{{"fromId", CHANGE}, {"toId", fixture::BIDDER}, {"asset", "stablecoins"},
                        {"amount", "5"}, {"feePayerId", fixture::PAYER}};
    LOGOS_ASSERT(f.module.moveTokens(fill).contains("proofId"));
    LOGOS_ASSERT_EQ(f.sentKinds().at(CHANGE_HEX), std::string("public"));
    LOGOS_ASSERT_EQ(f.sentKinds().at(fixture::BIDDER_HEX), std::string("private_owned"));
    f.answer(json{{"success", true}, {"tx_hash", TX}}.dump());
    // The network's own token has no program code to read from the chain, or to run.
    auto money = fill;
    money["asset"] = "native";
    money["fromId"] = fixture::PAYER;
    const auto moved = f.module.moveTokens(money);
    LOGOS_ASSERT_EQ(moved.value("error", std::string()), std::string());
    LOGOS_ASSERT(moved.contains("proofId"));
    LOGOS_ASSERT(f.wallet().program_sizes == std::vector<std::size_t>(1, 0));
    LOGOS_ASSERT(f.wallet().program_kinds.at(0).find(std::string(64, '0')) != std::string::npos);
    f.answer(json{{"success", true}, {"tx_hash", TX}}.dump());
    // Between public accounts nothing is proven.
    auto open = fill;
    open["toId"] = CHANGE;
    open["fromId"] = fixture::PAYER;
    LOGOS_ASSERT_EQ(f.module.moveTokens(open).at("transactionId"), json(TX));
    open["feePayerId"] = fixture::BIDDER;
    LOGOS_ASSERT_EQ(f.module.moveTokens(open).at("error"), json("private_payer_not_possible"));
}

LOGOS_TEST(a_private_accounts_states_are_counted_also_after_a_restart) {
    std::string pattern = (std::filesystem::temp_directory_path() / "liquidation-XXXXXX").string();
    LOGOS_ASSERT(mkdtemp(pattern.data()) != nullptr);
    const auto read = [&](PrivateFixture& f, const char* nonce) {
        f.wallet().private_accounts[fixture::BIDDER_HEX]["nonce"] = nonce;
        return f.module.accountNonces({{"accountIds", {fixture::BIDDER, fixture::PAYER}}}).at("nonces");
    };
    {
        PrivateFixture f;
        f.module._logosCoreSetContext_("", "test", pattern);
        LOGOS_ASSERT_EQ(read(f, "9000").at(fixture::BIDDER), json("0"));
        LOGOS_ASSERT_EQ(read(f, "9000").at(fixture::BIDDER), json("0"));
        LOGOS_ASSERT_EQ(read(f, "12").at(fixture::BIDDER), json("1"));
        LOGOS_ASSERT_EQ(read(f, "12").at(fixture::PAYER), json("0"));
    }
    PrivateFixture f;
    f.module._logosCoreSetContext_("", "test", pattern);
    LOGOS_ASSERT_EQ(read(f, "12").at(fixture::BIDDER), json("1"));
    // A state seen before is the same as before, never a new one.
    LOGOS_ASSERT_EQ(read(f, "9000").at(fixture::BIDDER), json("0"));
    for (int state = 0; state < 150; ++state)
        LOGOS_ASSERT_EQ(read(f, std::to_string(100000 + state).c_str()).at(fixture::BIDDER), json(std::to_string(state + 2)));
    LOGOS_ASSERT_EQ(read(f, "100149").at(fixture::BIDDER), json("151"));
    LOGOS_ASSERT(f.sequencer.asked.count(fixture::BIDDER) == 0);
    std::filesystem::remove_all(pattern);
    // Where it can't be kept, it isn't given: a wrong count could send twice.
    LOGOS_ASSERT_EQ(f.module.accountNonces({{"accountIds", {fixture::BIDDER}}}).at("error"), json("private_state_not_saved"));
}
