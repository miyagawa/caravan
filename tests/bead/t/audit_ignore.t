# bead: bead.toml's [[audit.ignore]] entries (PER-241) acknowledge one advisory each, by id:
# `bead audit` hides it and says how many it hid, --json lists them, the exit status leaves
# them out, and the checks other commands make (list --outdated) skip them. An expired
# `until` reports it again; an entry matching nothing is a warning; one without a reason is
# an error naming the line. The advisory feeds are fixtures: Try-Tiny 0.31 has two
# advisories, Test-Fatal one.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use JSON::PP;
use Path::Tiny;

my $bead = Bead::Test::bead_bin();
my $app = cli();

$app->write_cpanfile("requires 'Try::Tiny', '< 0.32';\nrequires 'Test::Fatal';\n");
$app->cmd_ok($bead, "install");

my $feeds = Path::Tiny->tempdir;
$feeds->child('release.json')->spew(<<'JSON');
{"meta": {"date": "2026-01-01"}, "dists": {
  "Try-Tiny": {"advisories": [
    {"id": "CPANSA-Try-Tiny-9001", "affected_versions": ["<=0.31"], "fixed_versions": [">=0.32"], "severity": "high", "description": "fixed in 0.32"},
    {"id": "CPANSA-Try-Tiny-9002", "affected_versions": [">0"], "severity": "low", "description": "no fix"}]},
  "Test-Fatal": {"advisories": [{"id": "CPANSA-Test-Fatal-9001", "affected_versions": [">0"], "severity": "medium", "description": "no fix either"}]}
}}
JSON
$feeds->child('live.json')->spew("{}\n");

# the shared cache, but for its advisory data: these fixtures mustn't replace the real feeds
my $shared = path($ENV{BEAD_CACHE_DIR} || Bead::Test::state_dir("cache"));
my $cache = Path::Tiny->tempdir;
symlink $_, $cache->child($_->basename) for grep { $_->basename ne 'audit' } $shared->children;
local $ENV{BEAD_CACHE_DIR} = "$cache";
local $ENV{BEAD_AUDIT_RELEASE_URL} = "file://" . $feeds->child('release.json');
local $ENV{BEAD_AUDIT_FEED_URL} = "file://" . $feeds->child('live.json');
delete local $ENV{BEAD_NO_AUDIT};

my $toml = $app->dir->child('bead.toml');
$toml->spew(<<'TOML');
[[audit.ignore]]
id = "CPANSA-Try-Tiny-9001"
reason = "patched in our Try-Tiny 0.31"

[[audit.ignore]]
id = "CPANSA-Test-Fatal-9001"
reason = "not used"
until = "2020-01-01"

[[audit.ignore]]
id = "CPANSA-Nope-1"
reason = "long gone"
TOML

$app->cmd($bead, "audit");
is $app->exit_code, 1, "the others are still open";
unlike $app->stdout, qr/^  CPANSA-Try-Tiny-9001/m, "the acknowledged advisory isn't listed";
like $app->stdout, qr/^  CPANSA-Try-Tiny-9002/m, "another advisory on the same dist is";
like $app->stdout, qr/^  CPANSA-Test-Fatal-9001.*\n(?:    .*\n)*    its acknowledgement in bead\.toml expired on 2020-01-01$/m, "an expired one reports again, saying so";
like $app->stdout, qr/^2 advisories for 2 of the \d+ dists in cpanfile\.snapshot$/m;
like $app->stdout, qr/^1 advisory acknowledged in bead\.toml: CPANSA-Try-Tiny-9001 \(Try-Tiny 0\.31\)$/m, "and counted";
like $app->stderr, qr{^! \S+/bead\.toml:11: audit\.ignore CPANSA-Nope-1 matches no advisory affecting cpanfile\.snapshot}m, "a stale entry warns";
unlike $app->stderr, qr/CPANSA-Try-Tiny-9001|CPANSA-Test-Fatal-9001/, "only that one";

$app->cmd($bead, "audit", "--json");
is $app->exit_code, 1;
my $j = decode_json($app->stdout);
is_deeply $j->{acknowledged}, [{id => "CPANSA-Try-Tiny-9001", dist => "Try-Tiny", version => "0.31", pathname => $j->{acknowledged}[0]{pathname}, reason => "patched in our Try-Tiny 0.31", until => undef}], "--json lists the acknowledged ones";
my @ids = map { $_->{id} } map { @{$_->{advisories}} } @{$j->{affected}};
is_deeply [sort @ids], ["CPANSA-Test-Fatal-9001", "CPANSA-Try-Tiny-9002"], "and leaves them out of affected";
my ($fatal) = grep { $_->{id} eq "CPANSA-Test-Fatal-9001" } map { @{$_->{advisories}} } @{$j->{affected}};
is $fatal->{acknowledgement_expired}, "2020-01-01";

$app->cmd($bead, "list", "--outdated");
like $app->stdout, qr/^ +! 1 advisory \(1 low\) affects 0\.31; 0\.3\d+ is affected too$/m, "list --outdated leaves the acknowledged one out"
  or diag $app->stdout;

# all acknowledged: nothing open, exit 0
$toml->spew(<<'TOML');
[[audit.ignore]]
id = "CPANSA-Try-Tiny-9001"
reason = "patched"
until = "2099-12-31"
[[audit.ignore]]
id = "CPANSA-Try-Tiny-9002"
reason = "not used"
[[audit.ignore]]
id = "CPANSA-Test-Fatal-9001"
reason = "not used"
TOML
$app->cmd($bead, "audit");
is $app->exit_code, 0, "acknowledged advisories don't fail the audit" or diag $app->stdout . $app->stderr;
like $app->stdout, qr/^No open advisories for the \d+ dists in cpanfile\.snapshot\n3 advisories acknowledged in bead\.toml: /m;
is $app->stderr, "", "no warning";

$app->cmd($bead, "audit", "--fix");
is $app->exit_code, 0, "nor --fix";
like $app->stdout, qr/^No dist in cpanfile\.snapshot is affected by an open advisory\n3 advisories acknowledged/m;

$app->cmd($bead, "list", "--outdated");
unlike $app->stdout, qr/!/, "no advisory notes in list --outdated" or diag $app->stdout;

# a reason is required
$toml->spew("[[audit.ignore]]\nid = \"CPANSA-Try-Tiny-9001\"\n");
$app->cmd($bead, "audit");
is $app->exit_code, 2;
like $app->stderr, qr{\S+/bead\.toml:2: audit\.ignore entry CPANSA-Try-Tiny-9001 has no reason}, "missing reason: file and line";

done_testing;
