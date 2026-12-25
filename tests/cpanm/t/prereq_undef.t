use Bead::Test::Cpanm;
use Test::More;

run_L "Module::CPANfile";
run_L "./testdist/DepWithoutVersion";
like last_build_log, qr/\(undef\)/;

chdir "./testdist/DepWithoutVersion";
system 'make realclean';

done_testing;

