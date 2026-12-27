# bead cpm install -L DIR --use-install-command: each dist's own `make install` runs with
# DIR as its install base, as cpm passes INSTALL_BASE. It ran with the perl's site
# directories. BEAD_TEST_SITE_DIR stands in for the site library: no real perl is touched.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
my $app = cli(clean => 1);
my $dir = $app->dir;
my $site = $dir->child('site');
local $ENV{BEAD_TEST_SITE_DIR} = "$site";

# its `make install` also leaves a marker a copy of the build doesn't
my $root = $dir->child('build/Bead-Test-CpmHook-1');
$root->child('lib/Bead/Test')->mkpath;
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Bead::Test::CpmHook", VERSION => "1");
sub MY::postamble { <<'MAKE' }
install ::
	$(NOECHO) $(TOUCH) "$(DESTINSTALLSITELIB)/Bead-Test-CpmHook.installed"
MAKE
PL
$root->child('lib/Bead/Test/CpmHook.pm')->spew(qq{package Bead::Test::CpmHook;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Bead-Test-CpmHook-1.tar.gz'), "Bead-Test-CpmHook-1") == 0 or die;
my $dist = $dir->child('Bead-Test-CpmHook-1.tar.gz')->stringify;

$app->cmd($bead, "cpm", "install", "-L", "mine", "--use-install-command", $dist);
is $app->exit_code, 0 or diag $app->stderr;
my $lib = $dir->child('mine/lib/perl5');
ok $lib->child('Bead/Test/CpmHook.pm')->exists, "the module is in -L DIR";
ok $lib->child('Bead-Test-CpmHook.installed')->exists, "put there by the dist's make install";
ok !$site->child('lib/perl5/Bead/Test/CpmHook.pm')->exists, "and nothing went to the site library";
ok !$site->child('lib/perl5/Bead-Test-CpmHook.installed')->exists, "its marker neither";

$app->cmd($bead, "cpm", "install", "-g", "--use-install-command", $dist);
is $app->exit_code, 0 or diag $app->stderr;
ok $site->child('lib/perl5/Bead-Test-CpmHook.installed')->exists, "-g: into the site library";

done_testing;
