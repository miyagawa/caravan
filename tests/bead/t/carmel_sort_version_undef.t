# bead: a requirement on a module with no version (Module::CPANfile::Environment) takes
# the newest build of its dist, not the one built last. From Carmel's
# t/sort_version_undef.t (`carmel inject` is a `bead lib install` into the same BEAD_HOME).
use strict;
use Test::More;
use Config;
use Bead::Test;
use Bead::Test::CLI 'bead';

subtest 'dependency on subdep with version 0' => sub {
    my $app = cli(own_home => 1);
    my $builds = $app->{home}->child("builds/$Config{version}-$Config{archname}");

    $app->write_cpanfile('');
    $app->run_ok("lib", "install", "-L", "inject1", "Module::CPANfile");
    $app->run_ok("lib", "install", "-L", "inject2", 'Module::CPANfile@1.0002');
    ok -d $builds->child("MIYAGAWA/Module-CPANfile-1.0002"), "1.0002 is built, last";
    my @newer = grep !/-1\.0002$/, glob "$builds/MIYAGAWA/Module-CPANfile-*";
    is @newer, 1, "and a newer release";

    $app->write_cpanfile(<<EOF);
requires 'Module::CPANfile::Environment';
EOF

    $app->run_ok("install");
    $app->run_ok("show", "Module::CPANfile");

    like $app->stdout, qr!^Module::CPANfile \(\d+\.\d+\) in \S*/Module-CPANfile-! or diag $app->stderr;
    unlike $app->stdout, qr!Module::CPANfile \(1\.0002! or diag $app->stderr;
    unlike $app->snapshot->find("Module::CPANfile")->name, qr/-1\.0002$/;
};

done_testing;
