# caravan: an empty or "0" PERL_CARTON_PATH or PERL_CARTON_CPANFILE is unset, as Carton
# reads them (`if ($ENV{PERL_CARTON_PATH})`, `... || $ENV{PERL_CARTON_CPANFILE}`):
# the cpanfile in the current directory, and local/
use strict;
use Test::More;
use Caravan::Test::CLI 'carton';

for my $value ('', '0') {
    subtest "set to '$value'" => sub {
        my $app = cli();
        $app->write_cpanfile("requires 'strict';\n");

        local $ENV{PERL_CARTON_PATH} = $value;
        local $ENV{PERL_CARTON_CPANFILE} = $value;
        $app->run_ok("install");
        ok $app->dir->child('cpanfile.snapshot')->exists, "the snapshot is the cpanfile's";
        ok $app->dir->child('local')->is_dir, "it installs into local/";
        ok !$app->dir->child('0')->exists, "not into a directory named 0";

        $app->run_ok("exec", "perl", "-e", 'print "ok"');
        is $app->stdout, "ok";
    };
}

done_testing;
