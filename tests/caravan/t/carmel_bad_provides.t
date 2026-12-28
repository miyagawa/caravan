# caravan: dists whose provides are odd (a package named after its file, a stale META)
# install, and their snapshot reads back. From Carmel's t/bad_provides.t.
use strict;
use Test::More;
use Path::Tiny;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

# https://github.com/miyagawa/Carmel/issues/89
subtest 'Time::Piece::MySQL' => sub {
    my $app = cli();

    $app->write_cpanfile(<<'EOF');
requires 'Time::Piece::MySQL';
requires 'Test::MockTime';
EOF

    $app->run_ok('install');
    like $app->snapshot->find('Time::Piece::MySQL')->name, qr/^Time-Piece-MySQL-[\d.]+$/, "Time-Piece-MySQL is in the snapshot";
    like $app->snapshot->find('Test::MockTime')->name, qr/^Test-MockTime-[\d.]+$/, "Test-MockTime is in the snapshot";
    $app->run_ok('exec', 'perl', '-MTime::Piece::MySQL', '-MTest::MockTime', '-e', 'print "ok"');
    is $app->stdout, "ok", "exec loads both";
};

# https://github.com/miyagawa/Carmel/issues/71
subtest 'Proc::PID::File::Fcntl' => sub {
    my $app = cli();

    $app->write_cpanfile(<<'EOF');
requires 'Proc::PID::File::Fcntl';
EOF

    # caravan: the dist's lockdefs.c calls `fprinf` (a typo); compilers that make implicit
    # function declarations an error (clang 16+, gcc 14+) can't build it, with cpanm either (PER-21)
    local $TODO = "Proc-PID-File-Fcntl 1.01 doesn't compile where implicit declarations are errors"
      unless implicit_decl_ok();
    $app->run_ok('install');
    my $entry = eval { $app->snapshot->find('Proc::PID::File::Fcntl') };
    like $entry && $entry->name, qr/^Proc-PID-File-Fcntl-[\d.]+$/, "Proc-PID-File-Fcntl is in the snapshot";
    $app->run_ok('exec', 'perl', '-MProc::PID::File::Fcntl', '-e', 'print "ok"');
};

# https://github.com/miyagawa/Carmel/issues/109
# caravan: a stale META.yml lists Net::SNMP::Util::OID.pm as a package; the snapshot must
# still be readable (by caravan and by Carton) for the next install
subtest 'Net::SNMP::Util' => sub {
    my $app = cli();

    $app->write_cpanfile(<<'EOF');
requires 'Net::SNMP::Util';
EOF

    $app->run_ok('install');
    my $snapshot = $app->dir->child('cpanfile.snapshot')->slurp;
    unlike $snapshot, qr/\.pm /, "no file names as packages";
    like $snapshot, qr/^      Net::SNMP::Util::OID /m;
    like $app->snapshot->find('Net::SNMP::Util')->name, qr/^Net-SNMP-Util-[\d.]+$/, "the snapshot reads back";
    $app->run_ok('install');
    $app->run_ok('install', '--frozen');
    $app->run_ok('exec', 'perl', '-MNet::SNMP::Util::OID', '-e', 'print "ok"');
    is $app->stdout, "ok", "exec loads Net::SNMP::Util::OID";
};

sub implicit_decl_ok {
    my $dir = Path::Tiny->tempdir;
    $dir->child("t.c")->spew("int main(void) { foo(); return 0; }\n");
    system("cd $dir && cc -c t.c >/dev/null 2>&1") == 0;
}

done_testing;
