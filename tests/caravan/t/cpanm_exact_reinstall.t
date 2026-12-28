# caravan: an installed module that satisfies the target is left alone, newer than CPAN's
# latest too (no downgrade), for a bare name and a range; --reinstall rebuilds it, downgrading to CPAN's latest; an
# exact version installs that release; a version nothing has fails. From cpanminus's
# xt/exact_reinstall.t (https://github.com/miyagawa/cpanminus/issues/229).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

# the installed .pm's inode: a new one once the module is installed again (its files are
# read-only). held_inode keeps the marked file open, so its inode isn't reused.
my $inode;
my $mark = sub { $inode = held_inode(module_file($lib, "Hash::MultiValue")) };
my $marked = sub { my $f = module_file($lib, "Hash::MultiValue"); $f && (stat $f)[1] == $inode };

# install the higher version than on CPAN
$app->run_ok("lib", "install", "-L", "lib", testdist($app, "Hash-MultiValue-1.200"));
is installed_version($lib, "Hash-MultiValue"), "1.200";

# ported: --skip-installed is the default
$mark->();
$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue");
like $app->stderr, qr/is up to date\. \(1\.200\)/, "by default don't downgrade";
is installed_version($lib, "Hash-MultiValue"), "1.200", "1.200 stays";
ok $marked->(), "not installed again";

# a range the installed 1.200 satisfies: up to date too, not CPAN's older latest
$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue>=0.10");
like $app->stderr, qr/is up to date\. \(1\.200\)/, "a range: don't downgrade either";
is installed_version($lib, "Hash-MultiValue"), "1.200", "1.200 stays";
ok $marked->(), "not installed again";

$app->run_ok("lib", "install", "-L", "lib", "--reinstall", "Hash::MultiValue");
my $latest = installed_version($lib, "Hash-MultiValue");
ok $latest && $latest < 1.2, "downgraded to CPAN's latest, $latest";
ok !installed($lib)->{"Hash-MultiValue-1.200"}, "1.200 replaced";

$mark->();
$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue");
like $app->stderr, qr/is up to date/;
ok $marked->(), "not installed again";

$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue\@0.13");
is installed_version($lib, "Hash-MultiValue"), "0.13";

$mark->();
$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue\@0.13");
like $app->stderr, qr/is up to date/;
ok $marked->(), "0.13 not installed again";

$app->run_ok("lib", "install", "-L", "lib", "--reinstall", "Hash::MultiValue\@0.13");
unlike $app->stderr, qr/is up to date/;
is installed_version($lib, "Hash-MultiValue"), "0.13";
ok module_file($lib, "Hash::MultiValue"), "Hash/MultiValue.pm is there after the reinstall";
ok !$marked->(), "reinstalled Hash-MultiValue-0.13";

$app->run_ok("lib", "install", "-L", "lib", "Hash::MultiValue"); # install the latest
is installed_version($lib, "Hash-MultiValue"), $latest;

$app->run_fails("lib", "install", "-L", "lib", "Hash::MultiValue\@999");
like $app->stderr, qr/Found .* which doesn't satisfy == 999/;

# ported: cpanm's "Hash::MultiValue~999" is the minimum 999
$app->run_fails("lib", "install", "-L", "lib", "Hash::MultiValue>=999");
like $app->stderr, qr/Found .* which doesn't satisfy 999/;
is installed_version($lib, "Hash-MultiValue"), $latest, "still $latest";

done_testing;
