#pragma once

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

    std::string account_id_from_base58(const std::string& id) {
        const auto entry = base58_ids.find(id);
        return entry == base58_ids.end() ? std::string() : entry->second;
    }
    std::string get_balance(const std::string&, bool is_public, logos::CallError*) {
        return is_public ? balance : "";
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
                                                logos::CallError*) {
        (dry_run ? dry_runs : submissions).push_back({ids, root, grants, message, payer, programs, fee_params});
        return dry_run ? dry_run_reply : reply;
    }
};
struct LogosModules {
    TestLezCore lez_core;
};
