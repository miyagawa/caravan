# caravan: caravan install writes cpanfile.snapshot, keeps its pin when the cpanfile loosens,
# builds a pinned release again when its build is gone, follows a changed pin, drops what
# the cpanfile no longer needs, installs a BackPAN release a snapshot names, and moves a
# pin a new requirement rules out. From Carmel's t/snapshot.t (its own CARAVAN_HOME instead
# of removes_artifacts: it deletes builds).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

sub loads {
    my($app, $module, $version, $what) = @_;
    local $Test::Builder::Level = $Test::Builder::Level + 1;
    $app->run("exec", "perl", "-M$module", "-e", "print $module->VERSION");
    is $app->stdout, $version, $what or diag $app->stderr;
}

subtest 'caravan install produces snapshot' => sub {
    my $app = cli(own_home => 1);

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny', '== 1.003';
EOF

    $app->run_ok("install");

    ok -e $app->dir->child("cpanfile.snapshot");

    # 1.003 is Class-Tiny-1.003-TRIAL on CPAN
    like( ($app->snapshot->distributions)[0]->name, qr/Class-Tiny-1\.003/ );

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny';
EOF

    $app->run_ok("install");
    like( ($app->snapshot->distributions)[0]->name, qr/Class-Tiny-1\.003/, "Use the version in snapshot" );
    loads($app, "Class::Tiny", "1.003", "... and exec loads it");

    my $artifact = $app->repo->find('Class::Tiny', '== 1.003');
    ok $artifact, "the build of 1.003" or return;
    $artifact->path->remove_tree({ safe => 0 });
    ok !-e $artifact->path;

    $app->run_ok("install");
    like $app->stderr, qr/\(built 1\)/;
    like $app->build_log, qr/^Built Class-Tiny-1\.003$/m, "1.003 is built again";
    ok -d $artifact->path, "... into the build cache";
    like( ($app->snapshot->distributions)[0]->name, qr/Class-Tiny-1\.003/ );
    loads($app, "Class::Tiny", "1.003", "exec loads the new build");

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny', '== 1.004';
EOF

    $app->run_ok("install");
    $app->run_ok("list");
    like $app->stdout, qr/^Class::Tiny \(1\.004\)$/m, "Bump the version";

    like( ($app->snapshot->distributions)[0]->name, qr/Class-Tiny-1\.004/ );

    $app->write_cpanfile(<<EOF);
requires 'Hash::MultiValue';
EOF

    $app->run_ok("install");

    my @dists = $app->snapshot->distributions;
    is @dists, 1;
    like( $dists[0]->name, qr/Hash-MultiValue-/,
          "snapshot does not have modules not used anymore" );
};

subtest 'backpan snapshot modules' => sub {
    my $app = cli();

    # ported: as in Carmel's test, "Parse::PMFile: 0.37" (with a colon) names no module
    # Parse::PMFile, so this pin doesn't hold and the newest release is installed
    $app->write_file('cpanfile.snapshot', <<EOF);
# carton snapshot format: version 1.0
DISTRIBUTIONS
  Parse-PMFile-0.37
    pathname: I/IS/ISHIGAKI/Parse-PMFile-0.37.tar.gz
    provides:
      Parse::PMFile: 0.37
EOF

    $app->write_cpanfile(<<EOF);
requires 'Parse::PMFile';
EOF

    $app->run_ok("install");

    unlike $app->stderr, qr/can't find an artifact for Parse::PMFile/i;
    ok $app->snapshot->find("Parse::PMFile"), "Parse::PMFile is in the snapshot";
    $app->run_ok("exec", "perl", "-MParse::PMFile", "-e", "1");

    # the same snapshot, well formed: the BackPAN release it pins is installed
    my $app2 = cli();
    $app2->write_file('cpanfile.snapshot', <<EOF);
# carton snapshot format: version 1.0
DISTRIBUTIONS
  Parse-PMFile-0.37
    pathname: I/IS/ISHIGAKI/Parse-PMFile-0.37.tar.gz
    provides:
      Parse::PMFile 0.37
EOF
    $app2->write_cpanfile(<<EOF);
requires 'Parse::PMFile';
EOF
    $app2->run_ok("install");
    is $app2->snapshot->find("Parse::PMFile")->pathname, "I/IS/ISHIGAKI/Parse-PMFile-0.37.tar.gz";
    loads($app2, "Parse::PMFile", "0.37", "exec loads the BackPAN release");
};

subtest 'caravan install on the first run with empty build cache' => sub {
    my $app = cli(own_home => 1);

    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.06';
EOF

    $app->run_ok("install");
    like( ($app->snapshot->distributions)[0]->name, qr/Try-Tiny-0\.06/ );

    for my $v (['Try::Tiny', '0.06'], ['Test::Fatal', '0.016']) {
        my $artifact = $app->repo->find($v->[0], "== $v->[1]");
        $artifact->path->remove_tree({ safe => 0 }) if $artifact;
    }

    # This used to be failing 50% of the time in Carmel
    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny';
requires 'Test::Fatal', '== 0.016'; # requires Try::Tiny 0.07
EOF
    $app->run_ok("install");
    unlike $app->stderr, qr/Can't merge requirement/i;
    my $log = $app->build_log;
    like $log, qr/^Built Try-Tiny-/m;
    like $log, qr/^Built Test-Fatal-0\.016$/m or diag $app->stderr;

    my($dist) = grep { $_->name =~ /Try-Tiny/ } $app->snapshot->distributions;
    if ($dist && $dist->name =~ /^Try-Tiny-(.*)/) {
        cmp_ok $1, '>', '0.07';
    } else {
        fail 'Try-Tiny not found in the snapshot';
    }
    ok $app->snapshot->find("Test::Fatal"), "Test::Fatal is in the snapshot";
    loads($app, "Test::Fatal", "0.016", "exec loads Test::Fatal 0.016");
};

done_testing;
