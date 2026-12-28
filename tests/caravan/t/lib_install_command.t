# caravan: `caravan lib install` copies builds, as cpm does; --use-install-command runs each
# dist's own `make install`, as cpanm does, from its build in the artifact repository
# (PER-184). Into -l/-L temp dirs and CARAVAN_TEST_SITE_DIR: no real perl is touched.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $app = cli();
my $dir = $app->dir;
my $site = $dir->child('site');
local $ENV{CARAVAN_TEST_SITE_DIR} = "$site";

# Caravan::Test::Hook's `make install` also leaves a marker the copy doesn't
my $root = $dir->child('build/Caravan-Test-Hook-1');
$root->child('lib/Caravan/Test')->mkpath;
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Caravan::Test::Hook", VERSION => "1");
sub MY::postamble { <<'MAKE' }
install ::
	$(NOECHO) $(TOUCH) "$(DESTINSTALLSITELIB)/Caravan-Test-Hook.installed"
MAKE
PL
$root->child('lib/Caravan/Test/Hook.pm')->spew(qq{package Caravan::Test::Hook;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Caravan-Test-Hook-1.tar.gz'), "Caravan-Test-Hook-1") == 0 or die;
my $dist = $dir->child('Caravan-Test-Hook-1.tar.gz')->stringify;

$app->run("lib", "install", "-l", "copied", $dist);
is $app->exit_code, 0 or diag $app->stderr;
ok $dir->child('copied/lib/perl5/Caravan/Test/Hook.pm')->exists, "lib install copies the build";
ok !$dir->child('copied/lib/perl5/Caravan-Test-Hook.installed')->exists, "... and doesn't run its make install";

for my $opt (qw(-l -L)) {
    my $to = "with$opt";
    $app->run("lib", "install", "--use-install-command", $opt, $to, $dist, "Try::Tiny");
    is $app->exit_code, 0 or diag $app->stderr;
    my $lib = $dir->child("$to/lib/perl5");
    ok $lib->child('Caravan/Test/Hook.pm')->exists, "--use-install-command $opt DIR installs into DIR";
    ok $lib->child('Caravan-Test-Hook.installed')->exists, "... running the dist's make install";
    ok $lib->child('Try/Tiny.pm')->exists, "... and its other targets'";
    my ($perllocal) = glob("$lib/*/perllocal.pod");
    like $perllocal && Path::Tiny::path($perllocal)->slurp, qr/Caravan::Test::Hook/, "... which writes perllocal.pod";
    my @meta = glob("$lib/*/.meta/Caravan-Test-Hook-1/install.json");
    ok @meta, "... and the install record";
    $app->run_ok("lib", "list", "-l", $to);
    like $app->stdout, qr/^Caravan::Test::Hook \(1\)$/m, "lib list shows it";
    like $app->stdout, qr/^Try::Tiny \(/m, "... and the other";
    $app->run_ok("lib", "uninstall", "-l", $to, "Caravan::Test::Hook", "Try::Tiny");
    ok !$lib->child('Caravan/Test/Hook.pm')->exists, "lib uninstall removes what make install's .packlist lists";
    ok !$lib->child('Try/Tiny.pm')->exists, "... for each";
}

# CARAVAN_TEST_SITE_DIR, standing in for the site library, is an install base
$app->run("lib", "install", "--use-install-command", $dist);
is $app->exit_code, 0 or diag $app->stderr;
ok $site->child('lib/perl5/Caravan-Test-Hook.installed')->exists, "--use-install-command into the site library";

$app->run_ok("lib", "install", "--help");
like $app->stdout, qr/--use-install-command/, "lib install --help lists --use-install-command";

done_testing;
