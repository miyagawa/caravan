# caravan: `caravan update Foo@VERSION` takes exactly that version, and one dist covers the two
# modules of a cpanfile that it provides. From Carmel's t/pin.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan update with a version' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny';
EOF

    $app->run_ok("install");

    like( $app->snapshot->find("Class::Tiny")->name, qr/Class-Tiny-/ );
    unlike( $app->snapshot->find("Class::Tiny")->name, qr/Class-Tiny-1\.003/ );

    $app->run_ok("update", 'Class::Tiny@1.003');

    $app->run_ok("list");
    like $app->stdout, qr/^Class::Tiny \(1\.003\)$/m, "Use the version given to update";

    # 1.003 is Class-Tiny-1.003-TRIAL on CPAN
    like( $app->snapshot->find("Class::Tiny")->name, qr/^Class-Tiny-1\.003\b/ );

    $app->run("exec", "perl", "-MClass::Tiny", "-e", 'print Class::Tiny->VERSION');
    is $app->stdout, "1.003", "exec loads Class::Tiny 1.003" or diag $app->stderr;
};

subtest 'Carmel bug #38: one URI dist for URI and URI::Escape' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'URI';
requires 'URI::Escape';
EOF

    $app->run_ok("install");
    $app->run_ok("update", 'URI@5.09');

    my @dists = grep { $_->name =~ /^URI-\d/ } $app->snapshot->distributions;
    is @dists, 1, "should have 1 URI dist to cover both";
    is $dists[0] && $dists[0]->name, "URI-5.09", "the one asked for";

    $app->run_ok("install");

    @dists = grep { $_->name =~ /^URI-\d/ } $app->snapshot->distributions;
    is @dists, 1, "should have 1 URI dist after running install again";
    is $dists[0] && $dists[0]->name, "URI-5.09", "still 5.09";

    $app->run("exec", "perl", "-MURI::Escape", "-MURI", "-e", 'print URI->VERSION');
    is $app->stdout, "5.09", "exec loads URI 5.09" or diag $app->stderr;
};

done_testing;
