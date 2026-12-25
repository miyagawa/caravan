# bead: `bead lib install --use-install-command` into a perl's real site library runs each
# dist's `make install` with the perl's own install directories (PER-184). Only under the
# throwaway scratch perl.
use strict;
use Bead::Test;
BEGIN { Bead::Test::site_perl_required() }
use Test::More;
use Config;
use Bead::Test::CLI 'carmel';

delete $ENV{BEAD_TEST_SITE_DIR};
my $bead = Bead::Test::bead_bin();
my $app = cli();
my $dir = $app->dir;

my $root = $dir->child('build/Bead-Test-SiteHook-1');
$root->child('lib/Bead/Test')->mkpath;
$root->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => "Bead::Test::SiteHook", VERSION => "1");
sub MY::postamble { <<'MAKE' }
install ::
	$(NOECHO) $(TOUCH) "$(DESTINSTALLSITELIB)/Bead-Test-SiteHook.installed"
MAKE
PL
$root->child('lib/Bead/Test/SiteHook.pm')->spew(qq{package Bead::Test::SiteHook;\nour \$VERSION = "1";\n1;\n});
system("tar", "-C", $dir->child('build'), "-czf", $dir->child('Bead-Test-SiteHook-1.tar.gz'), "Bead-Test-SiteHook-1") == 0 or die;
my $dist = $dir->child('Bead-Test-SiteHook-1.tar.gz')->stringify;

my $sitelib = $Config{installsitelib};
my $marker = "$sitelib/Bead-Test-SiteHook.installed";
unlink $marker;

$app->cmd($bead, "lib", "install", "--perl", $^X, $dist);
is $app->exit_code, 0 or diag $app->stderr;
ok -e "$sitelib/Bead/Test/SiteHook.pm", "lib install copies into the site library";
ok !-e $marker, "... without running make install";

$app->cmd($bead, "lib", "install", "--perl", $^X, "--use-install-command", $dist);
is $app->exit_code, 0 or diag $app->stderr;
ok -e "$sitelib/Bead/Test/SiteHook.pm", "--use-install-command installs into the site library";
ok -e $marker, "... running the dist's make install";
ok -e "$Config{installsitearch}/auto/Bead/Test/SiteHook/.packlist", "... which writes its .packlist there";
my $perllocal = "$Config{installarchlib}/perllocal.pod";
ok -e $perllocal && do { open my $fh, '<', $perllocal; local $/; <$fh> =~ /Bead::Test::SiteHook/ }, "... and perllocal.pod, as make install does";

$app->cmd_ok($bead, "lib", "list", "--perl", $^X);
like $app->stdout, qr/^Bead::Test::SiteHook \(1\)$/m, "lib list shows it";
$app->cmd_ok($bead, "lib", "uninstall", "--perl", $^X, "Bead::Test::SiteHook");
ok !-e "$sitelib/Bead/Test/SiteHook.pm", "lib uninstall removes it";
unlink $marker;

done_testing;
