# caravan: caravan lib install's build and test steps read nothing from stdin, even when caravan's
# own stdin has input waiting. From cpanminus's xt/interactive_build_test.t, the half
# without --interactive (the main CLI has no such option).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");
my $out = $app->dir->child("answers-read");
$out->mkpath;

# `ask FILE` reads one line of stdin, a byte at a time, and writes it to $out/FILE
my $dist = $app->path("AskNobody");
$dist->child("lib")->mkpath;
$dist->child("t")->mkpath;
$dist->child("ask")->spew(<<"PL");
my (\$to) = \@ARGV;
my \$line = '';
while (sysread(STDIN, my \$c, 1)) { last if \$c eq "\\n"; \$line .= \$c }
open my \$f, '>', "$out/\$to" or die \$!;
print \$f "\$line\\n";
PL
$dist->child("Makefile.PL")->spew(<<'MF');
use ExtUtils::MakeMaker;
WriteMakefile(NAME => 'AskNobody', VERSION => '0.01');
sub MY::postamble { "pure_all :: build.txt\n\nbuild.txt :\n\t\$(FULLPERLRUN) ask build.txt\n" }
MF
$dist->child("t/ask.t")->spew(qq{print "1..1\\n";\nsystem(\$^X, "ask", "test.txt") == 0 or print "not ";\nprint "ok 1\\n";\n});
$dist->child("lib/AskNobody.pm")->spew("package AskNobody;\nour \$VERSION = '0.01';\n1;\n");

my $answers = $app->dir->child("answers");
$answers->spew("for the build\nfor the tests\n");
open my $saved, '<&', \*STDIN or die $!;
open STDIN, '<', "$answers" or die $!;
$app->run("lib", "install", "-L", "lib", "-t", "./AskNobody");
open STDIN, '<&', $saved or die $!;
is $app->exit_code, 0 or diag $app->stderr;
is installed_version($lib, "AskNobody"), "0.01", "installed";

sub answer { open my $f, '<', "$out/$_[0]" or return "(none)"; chomp(my $l = <$f> // ''); $l }
is answer("build.txt"), "", "the build reads nothing";
is answer("test.txt"), "", "nor do the tests";

done_testing;
