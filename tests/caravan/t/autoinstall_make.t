# caravan: make and `make install` run with PERL5_CPANPLUS_IS_RUNNING set, as Makefile.PL does.
# Module::AutoInstall's Makefile runs `Makefile.PL --installdeps` from make's config target, and
# that installs missing prereqs with CPAN.pm unless the variable is set. With split-deps, make
# runs before the runtime prereqs are installed (-w 2: split-deps needs more than one worker).
# `make install` reaches config through all. The dist's make fails here when the variable is
# missing.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();

my $app = cli(clean => 1);
$app->dir->child("Auto-Install-0.01/lib/Auto")->mkpath;
$app->write_file("Auto-Install-0.01/lib/Auto/Install.pm", "package Auto::Install;\nour \$VERSION = '0.01';\n1;\n");
$app->write_file("Auto-Install-0.01/Makefile.PL", <<'PL');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'Auto::Install', VERSION => '0.01', PREREQ_PM => { 'Try::Tiny' => 0 });
sub MY::postamble { "config :: installdeps\n\ninstalldeps ::\n\t\$(PERL) installdeps.pl\n" }
PL
$app->write_file("Auto-Install-0.01/installdeps.pl", <<'PL');
print "PERL5_CPANPLUS_IS_RUNNING=", ($ENV{PERL5_CPANPLUS_IS_RUNNING} // ''), "\n";
exit($ENV{PERL5_CPANPLUS_IS_RUNNING} ? 0 : 1);
PL
$app->cmd($^X, "-e", q{alarm shift; exec @ARGV or die $!}, "300", $caravan, "cpm", "install", "-w", "2", "-L", "lib", "./Auto-Install-0.01");
is $app->exit_code, 0, "make sees PERL5_CPANPLUS_IS_RUNNING" or diag $app->stderr;
$app->cmd_ok("perl", "-Ilib/lib/perl5", "-MAuto::Install", "-MTry::Tiny", "-e", "1");

$app->run("lib", "install", "--use-install-command", "-L", "installed", "./Auto-Install-0.01");
is $app->exit_code, 0, "make install sees PERL5_CPANPLUS_IS_RUNNING" or diag $app->stderr;
$app->cmd_ok("perl", "-Iinstalled/lib/perl5", "-MAuto::Install", "-e", "1");

done_testing;
