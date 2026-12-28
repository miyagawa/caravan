# caravan: a dist whose configure step prompts (Mail::Sender 0.8's Config.PL) doesn't wait for
# an answer, even with caravan's own stdin open and silent. From cpanminus's
# xt/interactive_build.t, which ran with --build-timeout 5 (the main CLI has no such
# option); here the install has to finish before the alarm. Mail::Sender 0.9 doesn't prompt:
# 0.8.23 is the last release that does.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $app = cli();
my $lib = $app->dir->child("lib");

# a dist of our own that reads STDIN unconditionally, with no terminal check
$app->path("Prompts/Makefile.PL")->spew(<<'PL');
use ExtUtils::MakeMaker;
my $answer = <STDIN>;
WriteMakefile(NAME => 'Prompts', VERSION => '0.01');
PL
$app->path("Prompts/Prompts.pm")->spew("package Prompts;\nour \$VERSION = '0.01';\n1;\n");

# stdin is a pipe that stays open: a build reading it would block
open my $saved, "<&", \*STDIN or die "dup STDIN: $!";
pipe my $r, my $w or die "pipe: $!";
open STDIN, "<&", $r or die "STDIN: $!";
local $SIG{ALRM} = sub { die "timed out: a build waits for input\n" };
for my $target ("dist:JENDA/Mail-Sender-0.8.23.tar.gz", "./Prompts") {
    alarm 300;
    $app->run("lib", "install", "-L", "lib", $target);
    alarm 0;
    is $app->exit_code, 0, $target or diag $app->stderr;
}
open STDIN, "<&", $saved or die "restore STDIN: $!";
close $w;

ok installed($lib)->{"Mail-Sender-0.8.23"}, "Mail-Sender-0.8.23 installed";
ok module_file($lib, "Mail::Sender");
is installed_version($lib, "Prompts"), "0.01";

done_testing;
