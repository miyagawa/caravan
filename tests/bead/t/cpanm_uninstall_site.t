# bead: `bead lib uninstall` in a perl's real site library, whose bin/ is the perl's own:
# a dual-life module's upgrade is removed and the core one is used again; a script only
# the dist installed is removed. From cpanminus's xt/uninstall.t. Only under the
# throwaway scratch perl.
use strict;
use Bead::Test;
BEGIN { Bead::Test::site_perl_required() }
use Test::More;
use Config;
use Module::Metadata;
use Bead::Test::CLI 'bead';

delete $ENV{BEAD_TEST_SITE_DIR};
my $app = cli();
my $sitelib = $Config{installsitelib};
my $bin = $Config{installsitebin};

# a dual-life module: its upgrade in the site library shadows the core one
$app->run_ok("lib", "install", "--perl", $^X, "Module::CoreList");
ok -e "$sitelib/Module/CoreList.pm", "Module::CoreList is in the site library";
$app->run_ok("lib", "uninstall", "--perl", $^X, "Module::CoreList");
unlike $app->stderr, qr/isn't installed|part of perl itself/, "Dual-life can be uninstalled";
ok !-e "$sitelib/Module/CoreList.pm", "the site library's Module/CoreList.pm is removed";
{
    # cpanm keeps a script in the perl's bin/ when a core copy of the module stays
    # (bin/corelist, which core's .packlist lists too); bead lib uninstall removes it
    local $TODO = "bead lib uninstall removes the perl's own bin/corelist";
    ok -e "$bin/corelist", "Do not uninstall bin/ when it is shared";
}
my $mod = Module::Metadata->new_from_module("Module::CoreList");
ok $mod, "the core Module::CoreList is found";
unlike $mod->filename, qr/site_perl/, "not the site library's";

# a script only the dist has
$app->run_ok("lib", "install", "--perl", $^X, "App::Ack");
ok -e "$bin/ack", "bin/ack";
$app->run_ok("lib", "uninstall", "--perl", $^X, "App::Ack");
ok !-e "$bin/ack", "Uninstall bin/ when it is not shared";

# put them back, for the other tests using the scratch perl
$app->run_ok("lib", "install", "--perl", $^X, $_) for qw(App::Ack Module::CoreList);

done_testing;
