# bead cpanm: BEAD_SHOW_LOGS=1 prints the failed steps' log tails, as the other commands
# do (cpanminus #552). Unset, the output is cpanm's: where build.log is.
use strict;
use Test::More;
use File::Temp ();
use Bead::Test;

my $bead = Bead::Test::bead_bin();
my $home = Bead::Test::tempdir();
local $ENV{BEAD_HOME} = "$home/bead";
local $ENV{PERL_CPANM_HOME} = "$home/cpanm";
delete local $ENV{PERL_CPANM_OPT};
delete local $ENV{BEAD_SHOW_LOGS};

my $dir = File::Temp::tempdir(CLEANUP => 1);
open my $mf, ">", "$dir/Makefile.PL" or die;
print $mf "die 'bead_show_logs_marker';\n";
close $mf;

my $out = `$bead cpanm -L $home/l $dir 2>&1`;
isnt $?, 0, "the install fails";
like $out, qr/See \S+build\.log for details/;
unlike $out, qr/bead_show_logs_marker/, "no log tail by default";

local $ENV{BEAD_SHOW_LOGS} = 1;
$out = `$bead cpanm -L $home/l $dir 2>&1`;
isnt $?, 0;
like $out, qr/^  \| bead_show_logs_marker/m, "the tail with BEAD_SHOW_LOGS=1" or diag $out;

done_testing;
