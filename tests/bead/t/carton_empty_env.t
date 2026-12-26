# bead: an empty PERL_CARTON_PATH or PERL_CARTON_CPANFILE is unset, as Carton reads them
# ($ENV{...} || the default): the cpanfile in the current directory, and local/
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

my $app = cli();
$app->write_cpanfile("requires 'strict';\n");

local $ENV{PERL_CARTON_PATH} = '';
local $ENV{PERL_CARTON_CPANFILE} = '';
$app->run_ok("install");
ok $app->dir->child('cpanfile.snapshot')->exists, "the snapshot is the cpanfile's";
ok $app->dir->child('local')->is_dir, "it installs into local/";

$app->run_ok("exec", "perl", "-e", 'print "ok"');
is $app->stdout, "ok";

done_testing;
