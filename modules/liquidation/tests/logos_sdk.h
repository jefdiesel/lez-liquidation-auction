#pragma once

#include <logos_async_result.h>
#include <logos_call_error.h>
#include <nlohmann/json.hpp>
#include <cstdint>
#include <functional>
#include <map>
#include <string>
#include <vector>

// Wallet test double for the generated universal dependency client.
struct TestLezCore {
    struct Submission {
        std::vector<std::string> accounts;
        std::uint64_t root;
        std::vector<bool> grants;
        std::vector<std::uint8_t> message;
        std::string payer;
        std::vector<std::string> programs;
        std::string fee_params;
    };
    std::map<std::string, std::string> base58_ids;
    nlohmann::json inventory = nlohmann::json::array();
    std::vector<Submission> dry_runs;
    std::vector<Submission> submissions;
    std::string dry_run_reply;
    std::string reply;
    std::string sequencer;
    std::string balance = "2000000";
    bool local_sequencer = false;

    // Another request that comes in while this module waits for the wallet's answer.
    std::function<void()> on_base58;
    std::string account_id_from_base58(const std::string& id) {
        if (auto nested = std::exchange(on_base58, nullptr)) nested();
        const auto entry = base58_ids.find(id);
        return entry == base58_ids.end() ? std::string() : entry->second;
    }
    std::string private_balance = "2000000";
    std::string get_balance(const std::string&, bool is_public, logos::CallError*) {
        return is_public ? balance : private_balance;
    }
    std::string getBlocks(const std::string&, const std::string&, logos::CallError*) {
        return local_sequencer ? "[]" : "";
    }
    std::string get_sequencer_addr(logos::CallError*) { return sequencer; }
    std::function<void()> on_list;
    nlohmann::json list_accounts(logos::CallError*) {
        if (on_list) on_list();
        return inventory;
    }
    std::string send_generic_public_transaction(const std::vector<std::string>& ids, std::uint64_t root,
                                                const std::vector<bool>& grants,
                                                const std::vector<std::uint8_t>& message,
                                                const std::string& payer,
                                                const std::vector<std::string>& programs,
                                                const std::string& fee_params, bool dry_run,
                                                logos::CallError* error, int timeout_ms) {
        send_timeout_ms = timeout_ms;
        if (!dry_run && late && error) {
            error->code = "timeout";
            return "";
        }
        (dry_run ? dry_runs : submissions).push_back({ids, root, grants, message, payer, programs, fee_params});
        return dry_run ? dry_run_reply : reply;
    }

    int send_timeout_ms = 0;
    // The wallet answers a real send too late.
    bool late = false;

    // Private accounts, as get_account_private returns them, and what was proven for them.
    std::map<std::string, nlohmann::json> private_accounts;
    std::int64_t height = 7;
    std::int64_t synced = 0;
    // The node refuses an answer with more blocks than this. 0: it never does.
    std::int64_t most_blocks = 0;
    int syncs = 0;
    // What the network made of them since the wallet last read its blocks.
    std::map<std::string, nlohmann::json> on_chain;
    // What a private run answers while one of the accounts holds nothing, as the wallet knows it.
    std::string without_holding;
    // The wallet can't read the blocks.
    bool away = false;
    std::vector<std::string> program_kinds;
    std::vector<std::size_t> program_sizes;
    std::function<void(logos::AsyncResult<std::string>)> answer;
    std::string get_account_private(const std::string& id, logos::CallError*) {
        const auto found = private_accounts.find(id);
        return found == private_accounts.end() ? "" : found->second.dump();
    }
    std::int64_t get_current_block_height(logos::CallError*) { return height; }
    std::int64_t get_last_synced_block(logos::CallError*) { return synced; }
    std::int64_t sync_to_block(std::int64_t block, logos::CallError*, int) {
        ++syncs;
        if (away || (most_blocks > 0 && block - synced > most_blocks)) return 1;
        synced = block;
        if (synced < height) return 0;
        for (const auto& [id, state] : on_chain) private_accounts[id] = state;
        on_chain.clear();
        return 0;
    }
    std::string send_generic_private_transaction_with_accounts(
        const std::vector<std::string>& accounts, std::uint64_t root, const std::vector<std::uint8_t>& message,
        const std::vector<std::uint8_t>& code, const std::string& kind,
        const std::vector<std::vector<std::uint8_t>>& codes, const std::vector<std::string>& kinds,
        const std::vector<std::string>& programs, const std::string& fee_params, bool dry_run, logos::CallError*,
        int = 0) {
        for (const auto& [id, state] : private_accounts)
            if (!without_holding.empty() && state.at("actor_states").empty()) return without_holding;
        program_kinds = kinds;
        program_kinds.insert(program_kinds.begin(), kind);
        program_sizes = {code.size()};
        for (const auto& other : codes) program_sizes.push_back(other.size());
        (dry_run ? dry_runs : submissions).push_back({accounts, root, {}, message, "", programs, fee_params});
        return dry_run ? dry_run_reply : reply;
    }
    void send_generic_private_transaction_with_accountsAsyncResult(
        const std::vector<std::string>& accounts, std::uint64_t root, const std::vector<std::uint8_t>& message,
        const std::vector<std::uint8_t>& code, const std::string& kind,
        const std::vector<std::vector<std::uint8_t>>& codes, const std::vector<std::string>& kinds,
        const std::vector<std::string>& programs, const std::string& fee_params, bool dry_run,
        std::function<void(logos::AsyncResult<std::string>)> callback, int) {
        send_generic_private_transaction_with_accounts(accounts, root, message, code, kind, codes, kinds, programs,
                                                       fee_params, dry_run, nullptr);
        answer = std::move(callback);
    }
};
struct LogosModules {
    TestLezCore lez_core;
};
