use strict;
use Test::More;
use Copper::XT::CLI 'carmel';

# https://github.com/miyagawa/Carmel/issues/89
subtest 'Time::Piece::MySQL' => sub {
    my $app = cli();

    $app->write_cpanfile(<<'EOF');
requires 'Time::Piece::MySQL';
requires 'Test::MockTime';
EOF

    $app->run_ok('install');
};

# https://github.com/miyagawa/Carmel/issues/71
subtest 'Proc::PID::File::Fcntl' => sub {
    my $app = cli();

    $app->write_cpanfile(<<'EOF');
requires 'Proc::PID::File::Fcntl';
EOF

    # copper: the dist's lockdefs.c calls `fprinf` (a typo); clang 16+ makes implicit
    # function declarations an error, so it doesn't build with cpanm either (PER-21)
    local $TODO = "Proc-PID-File-Fcntl 1.01 doesn't compile with clang 16+" if `cc --version 2>&1` =~ /clang/;
    $app->run_ok('install');
};

# https://github.com/miyagawa/Carmel/issues/109
# copper: a stale META.yml lists Net::SNMP::Util::OID.pm as a package; the snapshot must
# still be readable (by copper and by Carton) for the next install
subtest 'Net::SNMP::Util' => sub {
    my $app = cli();

    $app->write_cpanfile(<<'EOF');
requires 'Net::SNMP::Util';
EOF

    $app->run_ok('install');
    my $snapshot = $app->dir->child('cpanfile.snapshot')->slurp;
    unlike $snapshot, qr/\.pm /, "no file names as packages";
    like $snapshot, qr/^      Net::SNMP::Util::OID /m;
    $app->run_ok('install');
};

done_testing;
