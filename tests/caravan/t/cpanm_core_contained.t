# caravan: -L counts only core as installed: a core module upgraded in the perl's site library
# (Text::Balanced, core 2.04 in 5.36) is installed into DIR anyway, while -l sees the
# upgrade and leaves it; once DIR has the newest one, -L leaves it alone too.
# From cpanminus's xt/core_contained.t, which used CGI on perls older than 5.14 (CGI in
# core). Only under the throwaway scratch perl: it installs into its real site library.
use strict;
use Caravan::Test;
BEGIN { Caravan::Test::site_perl_required() }
use Test::More;
use Config;
use Module::CoreList;
use Module::Metadata;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

delete $ENV{CARAVAN_TEST_SITE_DIR};
my $app = cli();
my $lib = $app->dir->child("lib");
my $sitelib = $Config{installsitelib};
my $core = $Module::CoreList::version{$]}{"Text::Balanced"};
plan skip_all => "Text::Balanced isn't core in perl $]" unless $core;

# this upgrades Text::Balanced in the site library
$app->run_ok("lib", "install", "--perl", $^X, "Text::Balanced");
ok -e "$sitelib/Text/Balanced.pm", "Text::Balanced is upgraded in the site library";
my $upgraded = Module::Metadata->new_from_file("$sitelib/Text/Balanced.pm")->version->stringify;
cmp_ok $upgraded, '>', $core, "newer than core's $core";

# the control: -l counts the site library, so the upgrade is up to date
$app->run_ok("lib", "install", "--perl", $^X, "-l", "lib", "Text::Balanced");
like $app->stderr, qr/^Text::Balanced is up to date\. \(\Q$upgraded\E\)$/m, "-l sees the site library's upgrade";
ok !module_file($lib, "Text::Balanced"), "and installs nothing into DIR";

$app->run_ok("lib", "install", "--perl", $^X, "-L", "lib", "Text::Balanced");
is installed_version($lib, "Text-Balanced"), $upgraded, "-L doesn't count it: an upgraded core module is upgraded in DIR too";
ok module_file($lib, "Text::Balanced");
my $record = (glob "$lib/lib/perl5/*/.meta/Text-Balanced-*/install.json")[0];
my $mtime = (stat $record)[9];

sleep 1;
$app->run_ok("lib", "install", "--perl", $^X, "-L", "lib", "Text::Balanced");
like $app->stderr, qr/^Text::Balanced is up to date\. \(\Q$upgraded\E\)$/m, "this time DIR has it: it's left alone";
is +(stat $record)[9], $mtime, "and not installed again";

# back to core's, for the other tests using the scratch perl
$app->run_ok("lib", "uninstall", "--perl", $^X, "Text::Balanced");
ok !-e "$sitelib/Text/Balanced.pm", "the site library's upgrade is removed";

done_testing;
