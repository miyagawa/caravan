# bead: a module in the site library at the latest version is left alone; --reinstall
# rebuilds it. From cpanminus's xt/skip_installed.t.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;

my $app = cli();
my $site = $app->dir->child('site');
local $ENV{BEAD_TEST_SITE_DIR} = $site->stringify;
my $inode = sub { my $f = module_file($site, "CPAN::Test::Dummy::Perl5::Make"); $f && held_inode($f) };

$app->run_ok("lib", "install", "CPAN::Test::Dummy::Perl5::Make");
is installed_version($site, "CPAN-Test-Dummy-Perl5-Make"), "1.05";

# ported: --skip-installed is the default
my $before = $inode->();
$app->run_ok("lib", "install", "CPAN::Test::Dummy::Perl5::Make");
like $app->stderr, qr/CPAN::Test::Dummy::Perl5::Make is up to date\. \(1\.05\)/;
is $inode->(), $before, "not installed again";

# ported: cpanm's harness added --reinstall to every run
$app->run_ok("lib", "install", "--reinstall", "CPAN::Test::Dummy::Perl5::Make");
is installed_version($site, "CPAN-Test-Dummy-Perl5-Make"), "1.05";
ok module_file($site, "CPAN::Test::Dummy::Perl5::Make"), "the module is there after the reinstall";
isnt $inode->(), $before, "reinstalled";

done_testing;
