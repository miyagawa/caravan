# bead: `bead update` and `bead list --outdated` give advisories with no fixed release one
# line in all, where one a newer release fixes keeps its own; `bead audit` lists them all.
# The advisory feeds are fixtures: Try-Tiny 0.31 has one that 0.32 fixes, Test-Fatal one
# that no release fixes.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Path::Tiny;

my $bead = Bead::Test::bead_bin();
my $app = cli();

$app->write_cpanfile("requires 'Try::Tiny', '< 0.32';\nrequires 'Test::Fatal';\n");
$app->cmd_ok($bead, "install");

my $feeds = Path::Tiny->tempdir;
$feeds->child('release.json')->spew(<<'JSON');
{"meta": {"date": "2026-01-01"}, "dists": {
  "Try-Tiny": {"advisories": [{"id": "CPANSA-Try-Tiny-9001", "affected_versions": ["<=0.31"], "fixed_versions": [">=0.32"], "severity": "high", "description": "fixed in 0.32"}]},
  "Test-Fatal": {"advisories": [{"id": "CPANSA-Test-Fatal-9001", "affected_versions": [">0"], "severity": "low", "description": "no fix"}]}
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

$app->cmd($bead, "list", "--outdated");
is $app->exit_code, 1;
like $app->stdout, qr/^ +! 1 advisory \(1 high\) affects 0\.31; 0\.3\d+ fixes it$/m, "the outdated row keeps its note";
like $app->stdout, qr/^! 1 dist has advisories with no fixed release yet \(see `bead audit`\)$/m, "one line for the rest";
unlike $app->stdout, qr/Affected, with no newer release|Test-Fatal/, "no section listing them";

$app->cmd($bead, "update");
like $app->stdout, qr/^Still affected \(see `bead audit`\):\n  Try-Tiny 0\.31: 1 advisory \(1 high\); 0\.3\d+ fixes them: held back by the cpanfile's Try::Tiny < 0\.32/m, "a fixable one keeps its own line"
  or diag $app->stdout . $app->stderr;
like $app->stdout, qr/^! 1 dist has advisories with no fixed release yet \(see `bead audit`\)$/m;
unlike $app->stdout, qr/no newer release yet|Test-Fatal/;

$app->cmd($bead, "audit");
is $app->exit_code, 1;
like $app->stdout, qr/Test-Fatal/, "bead audit lists every one";
like $app->stdout, qr/Try-Tiny/;

done_testing;
