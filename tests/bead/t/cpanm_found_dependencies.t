# bead cpanm: "==> Found dependencies: ..." is cpanm's diag, printed unless --quiet, as
# cpanm does. bead's own commands show it only with -v.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;

my $bead = Bead::Test::bead_bin();
my $home = Bead::Test::tempdir();
local $ENV{BEAD_HOME} = "$home/bead";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};

my $dir = File::Temp::tempdir(CLEANUP => 1);
mkdir "$dir/lib";
open my $pm, ">", "$dir/lib/Bead_FoundDeps.pm" or die;
print $pm "package Bead_FoundDeps; our \$VERSION = '0.01'; 1;\n";
close $pm;
open my $mf, ">", "$dir/Makefile.PL" or die;
print $mf "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'Bead_FoundDeps', VERSION => '0.01', PREREQ_PM => { 'Try::Tiny' => 0 });\n";
close $mf;

my $out = `$bead cpanm -n -L $home/l1 --installdeps $dir 2>&1`;
is $?, 0, "installdeps" or diag $out;
like $out, qr/^==> Found dependencies: Try::Tiny$/m, "printed by default";

$out = `$bead cpanm -nq -L $home/l2 --installdeps $dir 2>&1`;
is $?, 0, "installdeps -q" or diag $out;
unlike $out, qr/Found dependencies/, "not with --quiet";

done_testing;
