# --interactive: a Makefile.PL's prompt() reads its answer from stdin, instead of
# taking the default
use strict;
use Test::More;
use Bead::Test::Cpanm;

my $dist = "$ENV{PERL_CPANM_HOME}/Ask-0.01";
mkdir $dist or die $!;
mkdir "$dist/lib" or die $!;
open my $mf, '>', "$dist/Makefile.PL" or die $!;
print $mf <<'MF';
use ExtUtils::MakeMaker;
my $name = prompt("Your name?", "nobody");
open my $f, '>', 'answer.txt' or die $!;
print $f "$name\n";
close $f;
WriteMakefile(NAME => 'Ask', VERSION => '0.01');
MF
close $mf;
open my $pm, '>', "$dist/lib/Ask.pm" or die $!;
print $pm "package Ask;\nour \$VERSION = '0.01';\n1;\n";
close $pm;

my $answer = "$ENV{PERL_CPANM_HOME}/answer";
open my $fh, '>', $answer or die $!;
print $fh "hello\n";
close $fh;

open my $saved, '<&', \*STDIN or die $!;
open STDIN, '<', $answer or die $!;
{ local $ENV{NODIAG} = 1; run_L '--interactive', $dist }
open STDIN, '<&', $saved or die $!;

open my $got, '<', "$dist/answer.txt" or die "no answer.txt: Makefile.PL didn't run";
chomp(my $name = <$got>);
is $name, "hello", "the prompt's answer came from stdin";

done_testing;
