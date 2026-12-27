# --interactive: the build and the tests read stdin too, as every command cpanm runs
# does; without it they read nothing
use strict;
use Test::More;
use Bead::Test::Cpanm;

sub dist {
    my ($name) = @_;
    my $dist = "$ENV{PERL_CPANM_HOME}/$name-0.01";
    mkdir $dist or die $!;
    mkdir "$dist/$_" or die $! for qw(lib t);
    my %files = (
        # one line of stdin, a byte at a time: the next command reads the next line
        "ask" => <<'PL',
my ($to) = @ARGV;
my $line = '';
while (sysread(STDIN, my $c, 1)) { last if $c eq "\n"; $line .= $c }
open my $f, '>', $to or die $!;
print $f "$line\n";
PL
        "Makefile.PL" => <<"MF",
use ExtUtils::MakeMaker;
WriteMakefile(NAME => '$name', VERSION => '0.01');
sub MY::postamble { "pure_all :: build.txt\\n\\nbuild.txt :\\n\\t\\\$(FULLPERLRUN) ask build.txt\\n" }
MF
        "t/ask.t" => qq{print "1..1\\n";\nsystem(\$^X, "ask", "test.txt") == 0 or print "not ";\nprint "ok 1\\n";\n},
        "lib/$name.pm" => "package $name;\nour \$VERSION = '0.01';\n1;\n",
    );
    for my $f (sort keys %files) {
        open my $fh, '>', "$dist/$f" or die $!;
        print $fh $files{$f};
        close $fh;
    }
    $dist;
}
sub answer { open my $f, '<', "$_[0]/$_[1]" or return "(none)"; chomp(my $l = <$f> // ''); $l }

my $answers = "$ENV{PERL_CPANM_HOME}/answers";
open my $fh, '>', $answers or die $!;
print $fh "for the build\nfor the tests\n";
close $fh;

local $ENV{TEST} = 1;
local $ENV{NODIAG} = 1;
open my $saved, '<&', \*STDIN or die $!;

my $asks = dist("AskLater");
open STDIN, '<', $answers or die $!;
run_L '--interactive', $asks;
is answer($asks, "build.txt"), "for the build", "the build read stdin";
is answer($asks, "test.txt"), "for the tests", "and so did the tests";

my $quiet = dist("AskNobody");
open STDIN, '<', $answers or die $!;
run_L $quiet;
is answer($quiet, "build.txt"), "", "without --interactive the build reads nothing";
is answer($quiet, "test.txt"), "", "nor do the tests";
open STDIN, '<&', $saved or die $!;

done_testing;
