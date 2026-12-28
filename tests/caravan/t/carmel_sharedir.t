# caravan: File::ShareDir finds a dist's share dir in its build, under caravan exec. From
# Carmel's t/sharedir.t.
use strict;
use Test::More;
use Config;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'distribution with ShareDir' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'File::ShareDir';
EOF

    $app->run_ok("install");
    $app->run_ok("exec", "perl", "-e", "use File::ShareDir; print File::ShareDir::dist_dir('File-ShareDir')");

    # builds/<perl-version>-<archname>/<PAUSEID>/<dist>
    like $app->stdout, qr!/builds/\Q$Config{version}-$Config{archname}\E/REHSACK/File-ShareDir-[^/]+/blib/lib/auto/share/dist/File-ShareDir$! or diag $app->stderr;
    ok -d $app->stdout, "the share dir exists";
};

done_testing;
