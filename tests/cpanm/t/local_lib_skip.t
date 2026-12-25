use strict;
use Test::More;
use Bead::Test::Cpanm;
site_perl_required();

run "Data::Dump";

run_L "--skip-installed", "Data::Dump";
like last_build_log, qr/installed Data-Dump/; # should reinstall because it's not core

done_testing;

