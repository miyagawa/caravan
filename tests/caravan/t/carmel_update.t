# caravan: caravan update with a cpanfile mirror, of everything and of one module (the others
# stay), of a module the project doesn't have, and against an exact cpanfile pin. From
# Carmel's t/update.t.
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

subtest 'caravan update with mirrors' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
mirror 'https://cpan.metacpan.org';
requires 'Class::Tiny';
EOF

    $app->run_ok("install");
    $app->run_ok("update");
    like $app->snapshot->find("Class::Tiny")->name, qr/^Class-Tiny-1\.\d+$/;
    $app->run_ok("exec", "perl", "-MClass::Tiny", "-e", "1");
};

subtest 'caravan update' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny', '== 1.003';
EOF

    $app->run_ok("install");
    # 1.003 is Class-Tiny-1.003-TRIAL on CPAN
    like( ($app->snapshot->distributions)[0]->name, qr/Class-Tiny-1\.003/ );

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny';
EOF

    $app->run_ok("install");
    like( ($app->snapshot->distributions)[0]->name, qr/Class-Tiny-1\.003/, "Use the version in snapshot" );
    loads($app, "Class::Tiny", "1.003", "... and exec loads it");

    $app->run_ok("update");

    like( ($app->snapshot->distributions)[0]->name, qr/Class-Tiny-1\.00[6-9]/ );

    $app->run_ok("list");
    like $app->stdout, qr/^Class::Tiny \(1\.00[6-9]\)$/m, "Bump the version";
    my($new) = ($app->snapshot->distributions)[0]->name =~ /-(1\.\d+)$/;
    loads($app, "Class::Tiny", $new, "exec loads the new version");
};

subtest 'caravan update module' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny', '== 1.003';
requires 'Try::Tiny', '== 0.28';
EOF

    $app->run_ok("install");
    like( $app->snapshot->find("Class::Tiny")->name, qr/Class-Tiny-1\.003/ );

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny', '1.003';
requires 'Try::Tiny', '0.28';
EOF

    $app->run_ok("install");
    like( $app->snapshot->find("Class::Tiny")->name, qr/Class-Tiny-1\.003/, "Use the version in snapshot" );
    like( $app->snapshot->find("Try::Tiny")->name, qr/Try-Tiny-0\.28/, "Use the version in snapshot" );

    $app->run_ok("update", "Class::Tiny");
    unlike $app->stderr, qr/Try-Tiny/, "Try::Tiny is not affected";
    like( $app->snapshot->find("Class::Tiny")->name, qr/Class-Tiny-1\.00[6-9]/ );
    like( $app->snapshot->find("Try::Tiny")->name, qr/Try-Tiny-0\.28/ );

    $app->run_ok("list");
    like $app->stdout, qr/^Class::Tiny \(1\.00[6-9]\)$/m, "Bump the version";
    like $app->stdout, qr/^Try::Tiny \(0\.28\)$/m, "Try::Tiny stays";

    $app->run_ok("update", "Try::Tiny");
    like( $app->snapshot->find("Class::Tiny")->name, qr/Class-Tiny-1\.00[6-9]/ );
    like( $app->snapshot->find("Try::Tiny")->name, qr/Try-Tiny-/ );
    unlike( $app->snapshot->find("Try::Tiny")->name, qr/Try-Tiny-0\.28/ );

    my $snapshot = $app->dir->child("cpanfile.snapshot")->slurp_raw;
    $app->run_fails("update", "HTTP::Tiny");
    is $app->stderr, "error: HTTP::Tiny is not found in cpanfile or cpanfile.snapshot\n";
    is $app->dir->child("cpanfile.snapshot")->slurp_raw, $snapshot, "the snapshot is unchanged";
};

subtest 'caravan update with pinned cpanfile' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Class::Tiny', '== 1.003';
EOF
    $app->run_ok("install");
    $app->run_ok("update");

    $app->run_ok("list");
    like $app->stdout, qr/^Class::Tiny \(1\.003\)$/m, "Stay the version";

    $app->run_fails("update", 'Class::Tiny@1.008');
    like $app->stderr, qr/^error: requested version for Class::Tiny '== 1\.008' conflicts with version required in cpanfile '== 1\.003'/m;
    like $app->snapshot->find("Class::Tiny")->name, qr/Class-Tiny-1\.003/, "nothing updated";

    # ported: Carmel failed here ("conflicts with version required in cpanfile"); caravan
    # says the module is already at the newest version the cpanfile allows, and exits 0
    $app->run("update", 'Class::Tiny');
    is $app->exit_code, 0;
    like $app->stderr, qr/^Class::Tiny is up to date: Class-Tiny-1\.003\S* is the newest release the cpanfile's == 1\.003 allows$/m;
    like $app->snapshot->find("Class::Tiny")->name, qr/Class-Tiny-1\.003/, "nothing updated";
    loads($app, "Class::Tiny", "1.003", "exec loads 1.003");
};

done_testing;
