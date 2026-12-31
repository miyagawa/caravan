# caravan: `caravan audit ack ID --reason TEXT [--until DATE]` adds an [[audit.ignore]]
# entry to caravan.toml for an advisory affecting the snapshot. A CVE is written as the
# advisory's own id; an entry written as a CVE matches the advisory that has it. An id
# that affects nothing, one already acknowledged, an empty reason or an until that isn't
# after today is refused, and caravan.toml is left as it is. The advisory feeds are
# fixtures: Try-Tiny 0.31 has two advisories, Test-Fatal one (live feed, CVE only).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use JSON::PP;
use Path::Tiny;

my $app = cli();

$app->write_cpanfile("requires 'Try::Tiny', '< 0.32';\nrequires 'Test::Fatal';\n");
$app->run_ok("install");

my $feeds = Path::Tiny->tempdir;
$feeds->child('release.json')->spew(<<'JSON');
{"meta": {"date": "2026-01-01"}, "dists": {
  "Try-Tiny": {"advisories": [
    {"id": "CPANSA-Try-Tiny-9001", "cves": ["CVE-2026-9001"], "affected_versions": ["<=0.31"], "fixed_versions": [">=0.32"], "severity": "high", "description": "fixed in 0.32"},
    {"id": "CPANSA-Try-Tiny-9002", "cves": ["CVE-2026-9002"], "affected_versions": [">0"], "severity": "low", "description": "no fix"}]}
}}
JSON
$feeds->child('live.json')->spew(<<'JSON');
{"Test-Fatal": [{"cve_id": "CVE-2026-7001", "affected_versions": [">0"], "severity": "medium", "title": "no CPANSA id yet"}]}
JSON

# the shared cache, but for its advisory data: these fixtures mustn't replace the real feeds
my $shared = path($ENV{CARAVAN_CACHE_DIR} || Caravan::Test::state_dir("cache"));
my $cache = Path::Tiny->tempdir;
symlink $_, $cache->child($_->basename) for grep { $_->basename ne 'audit' } $shared->children;
local $ENV{CARAVAN_CACHE_DIR} = "$cache";
local $ENV{CARAVAN_AUDIT_RELEASE_URL} = "file://" . $feeds->child('release.json');
local $ENV{CARAVAN_AUDIT_FEED_URL} = "file://" . $feeds->child('live.json');
delete local $ENV{CARAVAN_NO_AUDIT};

my $toml = $app->dir->child('caravan.toml');
ok !$toml->exists, "no caravan.toml yet";

# a CVE: written as the advisory's CPANSA id, in a new caravan.toml
$app->run("audit", "ack", "CVE-2026-9001", "--reason", "we never call it");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Acknowledged CPANSA-Try-Tiny-9001 (CVE-2026-9001, Try-Tiny 0.31) in caravan.toml\n";
is $toml->slurp, qq{[[audit.ignore]]\nid = "CPANSA-Try-Tiny-9001"\nreason = "we never call it"\n};

$app->run("audit");
unlike $app->stdout, qr/^- \[\w+\] CPANSA-Try-Tiny-9001/m, "caravan audit hides it";
like $app->stdout, qr/^1 advisory acknowledged in caravan\.toml: CPANSA-Try-Tiny-9001 \(Try-Tiny 0\.31\)$/m;

# refused: caravan.toml stays as it is
my $before = $toml->slurp;
for my $case (
    [["CPANSA-Try-Tiny-9001", "--reason", "again"], qr{^error: CPANSA-Try-Tiny-9001 is acknowledged already, at \S+/caravan\.toml:2$}m, "acknowledged already"],
    [["CVE-2026-9001", "--reason", "again"], qr{^error: CPANSA-Try-Tiny-9001 is acknowledged already}m, "acknowledged already, by its CVE"],
    [["CPANSA-Nope-1", "--reason", "r"], qr/^error: CPANSA-Nope-1 isn't a known advisory$/m, "an id that names no advisory"],,
    [["CPANSA-Try-Tiny-9002", "--reason", "  "], qr/^error: --reason is empty/m, "an empty reason"],
    [["CPANSA-Try-Tiny-9002", "--reason", "r", "--until", "2020-01-01"], qr/^error: --until 2020-01-01 isn't after today/m, "an until that has passed"],
    [["CPANSA-Try-Tiny-9002", "--reason", "r", "--until", "2027-02-30"], qr/^error: --until must be a date such as 2027-06-30, not "2027-02-30"$/m, "an until that isn't a date"],
) {
    my ($args, $err, $name) = @$case;
    $app->run("audit", "ack", @$args);
    isnt $app->exit_code, 0, "$name: refused";
    like $app->stderr, $err, "$name: says why" or diag $app->stderr;
    is $toml->slurp, $before, "$name: caravan.toml is left as it is";
}

# usage errors: --reason is required, and ack takes only its own options
for my $args (["ack", "CPANSA-Try-Tiny-9002"], ["ack", "--reason", "r"], (map { ["ack", "CPANSA-Try-Tiny-9002", "--reason", "r", @$_] } ["--json"], ["--short"], ["--force"], ["--cooldown", "3d"], ["-i", "/tmp"]),
              ["--json", "ack", "CPANSA-Try-Tiny-9002", "--reason", "r"], ["--offline", "ack", "CPANSA-Try-Tiny-9002", "--reason", "r"],
              ["--cooldown", "3d", "ack", "CPANSA-Try-Tiny-9002", "--reason", "r"], ["-i", "/tmp", "ack", "CPANSA-Try-Tiny-9002", "--reason", "r"],
              ["--reason", "r"], ["fix", "--json"], ["--json", "fix"]) {
    $app->run("audit", @$args);
    is $app->exit_code, 2, "usage error: audit @$args";
}
is $toml->slurp, $before, "caravan.toml is left as it is";

# ack picks no versions: a cooldown setting it can't use doesn't stop it
{
    local $ENV{CARAVAN_COOLDOWN} = "14d";
    $app->run("audit", "ack", "CPANSA-Nope-1", "--reason", "r", "--offline");
    like $app->stderr, qr/^error: CPANSA-Nope-1 isn't a known advisory$/m, "CARAVAN_COOLDOWN=14d" or diag $app->stderr;
}

# an existing file keeps its text; --until is written; --offline reads the cache, not the
# feeds (gone now)
$toml->spew("# reviewed by the security team\n[perl]\ndownload = false\n\n$before");
my $release = $feeds->child('release.json')->slurp;
$feeds->child('release.json')->spew("{}\n");
$app->run("audit", "ack", "CPANSA-Try-Tiny-9002", "--reason", "not used", "--until", "2099-12-31", "--offline");
$feeds->child('release.json')->spew($release);
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/\ncaravan audit reports it again from 2099-12-31 \(UTC\)\n\z/, "says when it's reported again";
is $toml->slurp, qq{# reviewed by the security team\n[perl]\ndownload = false\n\n$before\n[[audit.ignore]]\nid = "CPANSA-Try-Tiny-9002"\nreason = "not used"\nuntil = "2099-12-31"\n};

# an advisory with only a CVE id keeps it
$app->run("audit", "ack", "CVE-2026-7001", "--reason", "no network");
like $app->stdout, qr/^Acknowledged CVE-2026-7001 \(Test-Fatal [\d.]+\) in caravan\.toml\n\z/;
like $toml->slurp, qr/id = "CVE-2026-7001"\n/;
$app->run("audit");
is $app->exit_code, 0, "all acknowledged" or diag $app->stdout . $app->stderr;
is $app->stderr, "", "no stale entry";

# an entry written as a CVE matches the advisory that has it, with no stale warning
$toml->spew(qq{[[audit.ignore]]\nid = "CVE-2026-9001"\nreason = "r"\n[[audit.ignore]]\nid = "CVE-2026-9002"\nreason = "r"\n[[audit.ignore]]\nid = "CVE-2026-7001"\nreason = "r"\n});
$app->run("audit", "--json");
is $app->exit_code, 0 or diag $app->stdout . $app->stderr;
my $j = decode_json($app->stdout);
is_deeply [sort map { $_->{id} } @{$j->{acknowledged}}], ["CPANSA-Try-Tiny-9001", "CPANSA-Try-Tiny-9002", "CVE-2026-7001"], "acknowledged by CVE";
is $app->stderr, "", "no stale warning";


# a CVE two dists' advisories share: --ack writes the one no entry names yet
$feeds->child('release.json')->spew(<<'JSON');
{"meta": {"date": "2026-01-02"}, "dists": {
  "Try-Tiny": {"advisories": [{"id": "CPANSA-Try-Tiny-9003", "cves": ["CVE-2026-5000"], "affected_versions": [">0"], "severity": "high", "description": "bundled library"}]},
  "Test-Fatal": {"advisories": [{"id": "CPANSA-Test-Fatal-9100", "cves": ["CVE-2026-5000"], "affected_versions": [">0"], "severity": "high", "description": "bundled library"}]}
}}
JSON
$feeds->child('live.json')->spew("{}\n");
$toml->spew(qq{[[audit.ignore]]\nid = "CPANSA-Try-Tiny-9003"\nreason = "r"\n});
$app->run("audit", "ack", "CVE-2026-5000", "--reason", "not built with it");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout, qr/^Acknowledged CPANSA-Test-Fatal-9100 \(CVE-2026-5000, Test-Fatal [\d.]+\) in caravan\.toml\nSkipped 1 that caravan\.toml acknowledges already\n\z/, "the advisory still open";
$app->run("audit", "ack", "CVE-2026-5000", "--reason", "again");
like $app->stderr, qr/^error: CPANSA-(?:Try-Tiny-9003|Test-Fatal-9100) is acknowledged already/m, "then all are";
# with none acknowledged, each advisory's own id: never the shared CVE
$toml->remove;
$app->run("audit", "ack", "CVE-2026-5000", "--reason", "not built with it");
like $app->stdout, qr/^Acknowledged 2 advisories in caravan\.toml:\n  CPANSA-Test-Fatal-9100 \(Test-Fatal [\d.]+\)\n  CPANSA-Try-Tiny-9003 \(Try-Tiny 0\.31\)\n\z/, "lists each";
is_deeply [$toml->slurp =~ /^id = "(.*)"$/mg], ["CPANSA-Test-Fatal-9100", "CPANSA-Try-Tiny-9003"], "each advisory's id";


# a pattern: one entry for each advisory it names that no entry names yet
$feeds->child('release.json')->spew(<<'JSON');
{"meta": {"date": "2026-01-03"}, "dists": {
  "Try-Tiny": {"advisories": [
    {"id": "CPANSA-Try-Tiny-2026-1", "affected_versions": [">0"], "severity": "high", "description": "one"},
    {"id": "CPANSA-Try-Tiny-2026-2", "affected_versions": [">0"], "severity": "high", "description": "two"},
    {"id": "CPANSA-Try-Tiny-2026-3", "affected_versions": [">0"], "severity": "high", "description": "three"},
    {"id": "CPANSA-Try-Tiny-2020-9", "affected_versions": ["<0.01"], "severity": "high", "description": "not this version"}]},
  "Test-Fatal": {"advisories": [{"id": "CPANSA-Test-Fatal-2026-1", "affected_versions": [">0"], "severity": "high", "description": "other dist"}]}
}}
JSON
$toml->spew(qq{[[audit.ignore]]\nid = "CPANSA-Try-Tiny-2026-2"\nreason = "r"\n});
$app->run("audit", "ack", "CPANSA-Try-Tiny-*", "--reason", "sandboxed");
is $app->exit_code, 0 or diag $app->stderr;
is $app->stdout, "Acknowledged 2 advisories in caravan.toml:\n  CPANSA-Try-Tiny-2026-1 (Try-Tiny 0.31)\n  CPANSA-Try-Tiny-2026-3 (Try-Tiny 0.31)\nSkipped 1 that caravan.toml acknowledges already\n";
is $toml->slurp, qq{[[audit.ignore]]\nid = "CPANSA-Try-Tiny-2026-2"\nreason = "r"\n\n[[audit.ignore]]\nid = "CPANSA-Try-Tiny-2026-1"\nreason = "sandboxed"\n\n[[audit.ignore]]\nid = "CPANSA-Try-Tiny-2026-3"\nreason = "sandboxed"\n};
$app->run("audit");
like $app->stdout, qr/^- \[\w+\] CPANSA-Test-Fatal-2026-1/m, "another dist's advisory is still reported";
$app->run("audit", "ack", "CPANSA-Try-Tiny-*", "--reason", "again");
like $app->stderr, qr/^error: All 3 advisories matching CPANSA-Try-Tiny-\* are acknowledged already in caravan\.toml$/m, "then all are";
$app->run("audit", "ack", "CPANSA-Nope-*", "--reason", "r");
like $app->stderr, qr/^error: CPANSA-Nope-\* isn't a known advisory$/m, "a pattern that names nothing";
$app->run("audit", "ack", "CPANSA-Try-Tiny-2020-9", "--reason", "r");
like $app->stderr, qr/^error: CPANSA-Try-Tiny-2020-9 doesn't affect cpanfile\.snapshot \(Try-Tiny 0\.31 isn't affected\), so there's nothing to acknowledge$/m, "an advisory the snapshot's version isn't affected by";

done_testing;
