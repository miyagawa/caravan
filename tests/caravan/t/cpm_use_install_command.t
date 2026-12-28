# caravan: caravan lib install -L DIR --use-install-command: each dist's own `make install` runs
# with DIR as its install base, and nothing goes to the perl's site directories; without -l
# or -L it installs into the site library. CARAVAN_TEST_SITE_DIR stands in for the site
# library: no real perl is touched. From what tests/caravan/t/cpm_use_install_command.t
# checked through `caravan cpm install -L DIR` and `-g`.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli(clean => 1);
my $dir = $app->dir;
my $site = $dir->child('site');
local $ENV{CARAVAN_TEST_SITE_DIR} = "$site";

# its `make install` also leaves a marker a copy of the build doesn't
my $root = $dir->child('build/Caravan-Test-CpmHook-1');
$root->child('lib/Caravan/Test')->mkpath;
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Caravan::Test::CpmHook", VERSION => "1");
sub MY::postamble { <<'MAKE' }
install ::
	$(NOECHO) $(TOUCH) "$(DESTINSTALLSITELIB)/Caravan-Test-CpmHook.installed"
MAKE
PL
$root->child('lib/Caravan/Test/CpmHook.pm')->spew(qq{package Caravan::Test::CpmHook;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Caravan-Test-CpmHook-1.tar.gz'), "Caravan-Test-CpmHook-1") == 0 or die;
my $dist = $dir->child('Caravan-Test-CpmHook-1.tar.gz')->stringify;

$app->run("lib", "install", "-L", "mine", "--use-install-command", $dist);
is $app->exit_code, 0 or diag $app->stderr;
my $mine = $dir->child('mine');
my $lib = $mine->child('lib/perl5');
ok $lib->child('Caravan/Test/CpmHook.pm')->exists, "the module is in -L DIR";
is installed_version($mine, 'Caravan-Test-CpmHook'), "1", "with its install record";
ok $lib->child('Caravan-Test-CpmHook.installed')->exists, "put there by the dist's make install";
ok !$site->child('lib/perl5/Caravan/Test/CpmHook.pm')->exists, "and nothing went to the site library";
ok !$site->child('lib/perl5/Caravan-Test-CpmHook.installed')->exists, "its marker neither";

$app->run("lib", "install", "--use-install-command", $dist);
is $app->exit_code, 0 or diag $app->stderr;
ok $site->child('lib/perl5/Caravan/Test/CpmHook.pm')->exists, "without -l or -L: into the site library";
ok $site->child('lib/perl5/Caravan-Test-CpmHook.installed')->exists, "by the dist's make install";
is installed_version($site, 'Caravan-Test-CpmHook'), "1", "with its install record";

done_testing;
