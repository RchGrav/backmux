#include "backmux/config.h"
#include "backmux/network.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static void test_names(void) {
    assert(backmux_network_name_valid("a"));
    assert(backmux_network_name_valid("0net"));
    assert(backmux_network_name_valid("my-net_01"));
    char max64[65];
    memset(max64, 'a', 64);
    max64[64] = '\0';
    assert(backmux_network_name_valid(max64));

    char too_long[66];
    memset(too_long, 'a', 65);
    too_long[65] = '\0';
    assert(!backmux_network_name_valid(too_long));

    assert(!backmux_network_name_valid(NULL));
    assert(!backmux_network_name_valid(""));
    assert(!backmux_network_name_valid("-bad"));
    assert(!backmux_network_name_valid("_bad"));
    assert(!backmux_network_name_valid("BadCase"));
    assert(!backmux_network_name_valid("../evil"));
    assert(!backmux_network_name_valid("a/b"));
    assert(!backmux_network_name_valid("a.b"));
    assert(!backmux_network_name_valid("a b"));

    assert(backmux_network_name_is_builtin("none"));
    assert(backmux_network_name_is_builtin("host"));
    assert(backmux_network_name_is_builtin("default"));
    assert(!backmux_network_name_is_builtin("mynet"));
    assert(!backmux_network_name_is_builtin(NULL));
}

static void test_hosts_valid(void) {
    assert(backmux_network_host_valid("api.example.com"));
    assert(backmux_network_host_valid("API.Example.COM"));
    assert(backmux_network_host_valid("*.example.com"));
    assert(backmux_network_host_valid("*.sub.example.com"));
    assert(backmux_network_host_valid("localhost"));
    assert(backmux_network_host_valid("127.0.0.1"));
    assert(backmux_network_host_valid("10.20.30.40"));
    assert(backmux_network_host_valid("::1"));
    assert(backmux_network_host_valid("2001:db8::1"));

    assert(!backmux_network_host_valid(NULL));
    assert(!backmux_network_host_valid(""));
    assert(!backmux_network_host_valid("*"));
    assert(!backmux_network_host_valid("*.*"));
    assert(!backmux_network_host_valid("*."));
    assert(!backmux_network_host_valid("*.com"));
    assert(!backmux_network_host_valid("foo*.example.com"));
    assert(!backmux_network_host_valid("https://example.com"));
    assert(!backmux_network_host_valid("http://example.com"));
    assert(!backmux_network_host_valid("example.com/path"));
    assert(!backmux_network_host_valid("example.com:443"));
    assert(!backmux_network_host_valid("127.0.0.1:8080"));
    assert(!backmux_network_host_valid("[::1]:443"));
    assert(!backmux_network_host_valid("user@example.com"));
    assert(!backmux_network_host_valid("a..b.com"));
    assert(!backmux_network_host_valid(".example.com"));
    assert(!backmux_network_host_valid("example.com."));
    assert(!backmux_network_host_valid("-a.example.com"));
    assert(!backmux_network_host_valid("a-.example.com"));
    assert(!backmux_network_host_valid("a b.com"));
    assert(!backmux_network_host_valid("a\tb.com"));
    assert(!backmux_network_host_valid("a\x01.com"));
}

static void test_wildcard_and_matching(void) {
    struct backmux_net_list list = {0};
    char err[128] = "";
    const char *text =
        "# Leading comment\n"
        "\n"
        "[custom]\n"
        "API.Example.ORG  # inline comment\n"
        "*.example.com\n"
        "127.0.0.1\n";
    assert(backmux_network_parse_text(text, "test.txt", &list, err, sizeof(err)) == 0);
    assert(list.count == 3);
    assert(strcmp(list.rules[0].host, "api.example.org") == 0);
    assert(strcmp(list.rules[0].section, "custom") == 0);
    assert(strcmp(list.rules[0].source, "test.txt") == 0);

    /* Exact match, case-insensitive. */
    assert(backmux_network_host_allowed(&list, "api.example.org"));
    assert(backmux_network_host_allowed(&list, "API.EXAMPLE.ORG"));
    assert(!backmux_network_host_allowed(&list, "sub.api.example.org"));

    /* Wildcard match: subdomains only, not apex, not suffix collision. */
    assert(backmux_network_host_allowed(&list, "a.example.com"));
    assert(backmux_network_host_allowed(&list, "a.b.example.com"));
    assert(backmux_network_host_allowed(&list, "A.B.EXAMPLE.COM"));
    assert(!backmux_network_host_allowed(&list, "example.com"));
    assert(!backmux_network_host_allowed(&list, "EXAMPLE.COM"));
    assert(!backmux_network_host_allowed(&list, "badexample.com"));
    assert(!backmux_network_host_allowed(&list, ".example.com"));
    assert(!backmux_network_host_allowed(&list, "example.com.evil.org"));

    /* IP literal. */
    assert(backmux_network_host_allowed(&list, "127.0.0.1"));
    assert(!backmux_network_host_allowed(&list, "127.0.0.2"));

    backmux_net_list_free(&list);
}

static void test_builtin_default_parses(void) {
    struct backmux_net_list list = {0};
    char err[256] = "";
    assert(backmux_network_parse_lines(backmux_default_allow_lines, "built-in default", &list, err, sizeof(err)) == 0);
    assert(list.count > 50);
    assert(backmux_network_host_allowed(&list, "api.anthropic.com"));
    assert(backmux_network_host_allowed(&list, "github.com"));
    assert(backmux_network_host_allowed(&list, "sub.githubcopilot.com"));
    assert(!backmux_network_host_allowed(&list, "githubcopilot.com"));
    assert(!backmux_network_host_allowed(&list, "evil.example.invalid"));
    backmux_net_list_free(&list);
}

static void test_parse_errors(void) {
    struct backmux_net_list list = {0};
    char err[128] = "";
    assert(backmux_network_parse_text("[unclosed\n", "bad.txt", &list, err, sizeof(err)) != 0);
    assert(err[0] != '\0');
    backmux_net_list_free(&list);

    err[0] = '\0';
    assert(backmux_network_parse_text("[]\n", "bad.txt", &list, err, sizeof(err)) != 0);
    backmux_net_list_free(&list);

    err[0] = '\0';
    assert(backmux_network_parse_text("https://bad.example.com\n", "bad.txt", &list, err, sizeof(err)) != 0);
    backmux_net_list_free(&list);
}

static void test_exclude_sections(void) {
    struct backmux_net_list full = {0};
    struct backmux_net_list filtered = {0};
    char err[256] = "";
    assert(backmux_network_load(NULL, "default", &full, err, sizeof(err)) == 0);
    assert(backmux_network_host_allowed(&full, "opencode.ai"));
    assert(backmux_network_host_allowed(&full, "api2.cursor.sh"));
    assert(backmux_network_host_allowed(&full, "api.anthropic.com"));

    const char *excludes[] = {"harness:opencode", "harness:cursor"};
    assert(backmux_network_load_filtered(NULL, "default", excludes, 2, &filtered, err, sizeof(err)) == 0);
    assert(filtered.count < full.count);
    assert(!backmux_network_host_allowed(&filtered, "opencode.ai"));
    assert(!backmux_network_host_allowed(&filtered, "api2.cursor.sh"));
    assert(backmux_network_host_allowed(&filtered, "api.anthropic.com"));
    for (size_t i = 0; i < filtered.count; i++) {
        assert(strcmp(filtered.rules[i].section, "harness:opencode") != 0);
        assert(strcmp(filtered.rules[i].section, "harness:cursor") != 0);
    }

    backmux_net_list_free(&filtered);
    backmux_net_list_free(&full);
}

int main(void) {
    test_names();
    test_hosts_valid();
    test_wildcard_and_matching();
    test_builtin_default_parses();
    test_parse_errors();
    test_exclude_sections();
    puts("network_test: PASS");
    return 0;
}
