# bead cpanm: with no targets on the command line, they're read from a stdin that isn't a
# terminal, as cpanm does (`cpan-outdated -p | cpanm`, cpanminus #506); `#` starts a comment
use strict;
use Test::More;
use File::Temp ();
use Path::Tiny ();
use Bead::Test;

my $bead = Bead::Test::bead_bin();
my $home = Bead::Test::tempdir();
local $ENV{BEAD_HOME} = "$home/bead";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};

my $dir = File::Temp::tempdir(CLEANUP => 1);
open my $mf, ">", "$dir/Makefile.PL" or die;
print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead_Stdin', VERSION => '0.01', PREREQ_PM => { 'Bead::Stdin::Dep' => 0 });\n";
close $mf;

open my $in, ">", "$home/targets" or die;
print $in "# targets\n#\n  $dir   # the dist\n\n";
close $in;
my $out = `$bead cpanm -q --showdeps < $home/targets 2>&1`;
is $?, 0, "read from stdin" or diag $out;
like $out, qr/^Bead::Stdin::Dep$/m;
unlike $out, qr/Usage/;

# nothing outdated: `cpan-outdated -p | cpanm` has nothing to do, and says nothing
for my $empty ("/dev/null", "$home/comments") {
    Path::Tiny::path("$home/comments")->spew("# nothing\n\n");
    $out = `$bead cpanm < $empty 2>&1`;
    is $?, 0, "no targets in $empty: exit 0";
    is $out, "", "and no output";
}

done_testing;
