# bead: `bead lib install/list/uninstall` install modules outside a project, into a perl's
# site library (-l DIR: a local::lib; -L DIR: a self-contained one) (PER-138).
# BEAD_TEST_SITE_DIR stands a temp dir in for the site library: no real perl is touched.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';


my $bead = Bead::Test::bead_bin();
my $app = cli();
$app->cmd_ok("git", "init", "-q", ".");
my $dir = $app->dir;
my $site = $dir->child('site');
local $ENV{BEAD_TEST_SITE_DIR} = "$site";

# into the site library
$app->cmd($bead, "lib", "install", "Try::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stderr, qr/^Installed \d+ dists? into \Q$site\E\S* \(perl 5\.\d+\.\d+\)$/m, "the summary says where and for which perl";
unlike $app->stderr, qr/Installing into/, "... and nothing says it up front";
ok $site->child('lib/perl5/Try/Tiny.pm')->exists, "installed into the site library";
my @packlist = glob("$site/lib/perl5/*/auto/Try/Tiny/.packlist");
ok @packlist, "... with a .packlist";

$app->cmd_ok($bead, "lib", "list");
like $app->stdout, qr/^Try::Tiny \(\d[\d.]*\)$/m, "lib list shows it";

$app->cmd($bead, "lib", "install", "Try::Tiny");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout . $app->stderr, qr/Try::Tiny is up to date/, "installing it again keeps the newest release";
unlike $app->stderr, qr/Installing into|Installed /, "... and with nothing to do says only that";

$app->cmd_ok($bead, "lib", "uninstall", "--dry-run", "Try::Tiny");
like $app->stdout, qr/^Would remove Try-Tiny-[\d.]+ from /m, "--dry-run says what it would remove";
like $app->stdout, qr{Try/Tiny\.pm$}m, "... the module's files";
ok $site->child('lib/perl5/Try/Tiny.pm')->exists, "... and removes nothing";

$app->cmd_ok($bead, "lib", "uninstall", "Try::Tiny");
like $app->stderr, qr/^Removed Try-Tiny-[\d.]+ /m, "lib uninstall removes it";
like $app->stderr, qr/Dependencies stay installed/, "... and says dependencies stay";
ok !$site->child('lib/perl5/Try/Tiny.pm')->exists, "... its files";
my @meta = glob("$site/lib/perl5/*/.meta/Try-Tiny-*");
ok !@meta, "... and its install record";
$app->cmd_ok($bead, "lib", "list");
unlike $app->stdout, qr/Try::Tiny/, "lib list doesn't show it any more";

$app->cmd($bead, "lib", "uninstall", "strict");
isnt $app->exit_code, 0, "uninstalling a core module fails";
like $app->stderr, qr/strict is part of perl itself/, "... and says why";
$app->cmd($bead, "lib", "uninstall", "No::Such::Module");
isnt $app->exit_code, 0, "uninstalling what isn't there fails";
like $app->stderr, qr/^error: No::Such::Module isn't installed in /m;

# a lib that isn't there: list and uninstall fail, naming it, rather than finding it empty
my $missing = $dir->child('no-such-lib');
for my $opt ("-l", "-L") {
    $app->cmd($bead, "lib", "list", $opt, "$missing");
    is $app->exit_code, 1, "lib list $opt with a missing directory fails";
    like $app->stderr, qr/^error: \Q$missing\E doesn't exist$/m, "... naming it";
    unlike $app->stderr, qr/No distributions installed/, "... rather than listing nothing";
}
$app->cmd($bead, "lib", "uninstall", "-l", "$missing", "Try::Tiny");
is $app->exit_code, 1, "lib uninstall with a missing directory fails";
like $app->stderr, qr/^error: \Q$missing\E doesn't exist$/m, "... naming it";
$app->write_file("not-a-dir", "");
$app->cmd($bead, "lib", "list", "-l", "not-a-dir");
is $app->exit_code, 1, "lib list -l with a file fails";
like $app->stderr, qr/^error: \S*not-a-dir isn't a directory$/m, "... saying so";

# a target that can't be installed: the step's own line, then one error naming it
$app->cmd($bead, "lib", "install", "-l", "ll-missing", "Bead::No::Such::Module");
is $app->exit_code, 1, "a module that isn't on CPAN fails";
like $app->stderr, qr/^error: couldn't install Bead::No::Such::Module$/m, "... with one error naming it" or diag $app->stderr;
unlike $app->stderr, qr/error: (?:error|!)/, "... and no doubled prefix";

# an unwritable site library: refused before building, and no ~/perl5 fallback
my $ro = $dir->child('ro');
$ro->mkpath;
chmod 0555, "$ro";
{
    local $ENV{BEAD_TEST_SITE_DIR} = "$ro/site";
    $app->cmd($bead, "lib", "install", "Try::Tiny");
    is $app->exit_code, 2, "an unwritable site library is refused";
    like $app->stderr, qr/^error: can't write to /m, "... saying so";
    like $app->stderr, qr/bead lib install -l ~\/perl5/, "... and suggests a local::lib";
    unlike $app->stderr, qr/sudo/, "... never sudo";
    unlike $app->stderr, qr/Installing into|Fetching|Building/, "... before anything is built";
}
chmod 0755, "$ro";

# -l DIR: a local::lib, with its commands; the shell's PERL5LIB doesn't count as installed
$app->cmd($bead, "lib", "install", "-l", "ll", "App::FatPacker");
is $app->exit_code, 0 or diag $app->stderr;
ok $dir->child('ll/lib/perl5/App/FatPacker.pm')->exists, "-l DIR installs into DIR";
ok -x $dir->child('ll/bin/fatpack'), "... with its scripts in DIR/bin";
like $app->stderr, qr{export PERL5LIB="/\S*/ll/lib/perl5\$}, "... and says how to use it";
like $app->stderr, qr{export PATH="/\S*/ll/bin:}, "... and its commands";
$app->cmd_ok($bead, "lib", "list", "-l", "ll");
like $app->stdout, qr/^App::FatPacker \(/m, "lib list -l DIR";

$app->cmd($bead, "lib", "install", "-l", "a", "File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
$app->cmd("sh", "-c", "PERL5LIB=$dir/a/lib/perl5 exec $bead lib install -l b File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
ok $dir->child('b/lib/perl5/File/pushd.pm')->exists, "a module only on the shell's PERL5LIB is installed anyway";

# -L DIR: self-contained
$app->cmd($bead, "lib", "install", "-L", "cont", "File::pushd");
is $app->exit_code, 0 or diag $app->stderr;
ok $dir->child('cont/lib/perl5/File/pushd.pm')->exists, "-L DIR installs into DIR";

# a project's local::lib copy is refused
$dir->child('copy')->mkpath;
$dir->child('copy/.bead-rollout')->touch;
$app->cmd($bead, "lib", "install", "-l", "copy", "File::pushd");
is $app->exit_code, 2, "a bead install --local copy is refused";
like $app->stderr, qr/local::lib copy/;

# in a project: bead lib and bead cpm install -g use PATH's perl, not the one the project asks for
$app->write_cpanfile("requires 'perl', '5.099';\n");
{
    local $ENV{BEAD_NO_PERL_DOWNLOAD} = 1;
    $app->cmd($bead, "lib", "install", "File::pushd");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $site->child('lib/perl5/File/pushd.pm')->exists, "bead lib install in a project ignores its perl";
    $app->cmd($bead, "cpm", "install", "-g", "Try::Tiny");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $site->child('lib/perl5/Try/Tiny.pm')->exists, "bead cpm install -g in a project too";
}

# cpm -g as cpm does it: an active local::lib's install base wins over the site library
{
    my $base = $dir->child('llbase');
    local $ENV{PERL_MM_OPT} = "INSTALL_BASE=$base";
    local $ENV{PERL_MB_OPT} = qq{--install_base "$base"};
    $app->cmd($bead, "cpm", "install", "-g", "Test::Needs");
    is $app->exit_code, 0 or diag $app->stderr;
    ok $base->child('lib/perl5/Test/Needs.pm')->exists, "cpm install -g installs into PERL_MM_OPT's INSTALL_BASE";
    ok !$site->child('lib/perl5/Test/Needs.pm')->exists, "... not the site library";
}
# and an unwritable site library is refused before building: no ~/perl5 fallback (root
# writes through chmod 0555)
SKIP: {
    skip "root can write to a 0555 directory", 6 if $> == 0;
    my $ro = $dir->child('rosite');
    $ro->mkpath;
    chmod 0555, "$ro";
    my $home = $dir->child('fakehome');
    local $ENV{BEAD_TEST_SITE_DIR} = "$ro";
    local $ENV{HOME} = "$home";
    $app->cmd($bead, "cpm", "install", "-g", "Try::Tiny");
    is $app->exit_code, 1, "cpm install -g into an unwritable site library fails";
    like $app->stderr, qr/^! Can't write to \Q$ro\E\S* \(the site library of .+\)\.$/m, "... naming the site library";
    like $app->stderr, qr/-L DIR.*\n.*bead perl install/s, "... and suggesting -L DIR or a perl of one's own";
    like $app->stderr, qr/local::lib \(PERL_MM_OPT\)/, "... or a local::lib";
    unlike $app->stderr, qr/DONE|installed\./, "... before building anything";
    ok !$home->child('perl5')->exists, "... and installs nothing into ~/perl5";
    chmod 0755, "$ro";
}

$app->cmd($bead, "install", "-g", "Try::Tiny");
isnt $app->exit_code, 0, "bead install -g Foo fails";
like $app->stderr, qr/bead lib install Try::Tiny/, "... and points to bead lib install";

$app->cmd_ok($bead, "--help");
like $app->stdout, qr/^  lib\s+Manage CPAN modules outside a project, in a perl's site library or a local::lib$/m, "bead --help lists lib";
for my $cmd (qw(install list uninstall)) {
    $app->cmd_ok($bead, "lib", $cmd, "--help");
    like $app->stdout, qr/^Usage: bead lib \Q$cmd\E\b/m, "lib $cmd --help";
}

done_testing;
