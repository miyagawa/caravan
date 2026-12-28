# caravan: `caravan lib install --use-install-command` into a perl's real site library runs each
# dist's `make install` with the perl's own install directories (PER-184). Only under the
# throwaway scratch perl.
use strict;
use Caravan::Test;
BEGIN { Caravan::Test::site_perl_required() }
use Test::More;
use Config;
use Caravan::Test::CLI 'caravan';

delete $ENV{CARAVAN_TEST_SITE_DIR};
my $app = cli();
my $dir = $app->dir;

my $root = $dir->child('build/Caravan-Test-SiteHook-1');
$root->child('lib/Caravan/Test')->mkpath;
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Caravan::Test::SiteHook", VERSION => "1");
sub MY::postamble { <<'MAKE' }
install ::
	$(NOECHO) $(TOUCH) "$(DESTINSTALLSITELIB)/Caravan-Test-SiteHook.installed"
MAKE
PL
$root->child('lib/Caravan/Test/SiteHook.pm')->spew(qq{package Caravan::Test::SiteHook;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Caravan-Test-SiteHook-1.tar.gz'), "Caravan-Test-SiteHook-1") == 0 or die;
my $dist = $dir->child('Caravan-Test-SiteHook-1.tar.gz')->stringify;

my $sitelib = $Config{installsitelib};
my $marker = "$sitelib/Caravan-Test-SiteHook.installed";
unlink $marker;

$app->run("lib", "install", "--perl", $^X, $dist);
is $app->exit_code, 0 or diag $app->stderr;
ok -e "$sitelib/Caravan/Test/SiteHook.pm", "lib install copies into the site library";
ok !-e $marker, "... without running make install";

$app->run("lib", "install", "--perl", $^X, "--use-install-command", $dist);
is $app->exit_code, 0 or diag $app->stderr;
ok -e "$sitelib/Caravan/Test/SiteHook.pm", "--use-install-command installs into the site library";
ok -e $marker, "... running the dist's make install";
ok -e "$Config{installsitearch}/auto/Caravan/Test/SiteHook/.packlist", "... which writes its .packlist there";
my $perllocal = "$Config{installarchlib}/perllocal.pod";
ok -e $perllocal && do { open my $fh, '<', $perllocal; local $/; <$fh> =~ /Caravan::Test::SiteHook/ }, "... and perllocal.pod, as make install does";

$app->run_ok("lib", "list", "--perl", $^X);
like $app->stdout, qr/^Caravan::Test::SiteHook \(1\)$/m, "lib list shows it";
$app->run_ok("lib", "uninstall", "--perl", $^X, "Caravan::Test::SiteHook");
ok !-e "$sitelib/Caravan/Test/SiteHook.pm", "lib uninstall removes it";
unlink $marker;

done_testing;
