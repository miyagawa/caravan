use strict;
use Test::More;
use Bead::XT::Cpanm;

run_L 'https://github.com/kazeburo/CPAN-Test-Dummy-ConfigDeps.git';
like last_build_log, qr/Checking if you have Module::CPANfile/;

done_testing;

