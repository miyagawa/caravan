use strict;
use Test::More;
use Path::Tiny;
use Bead::Test::CLI 'carmel';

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

    # bead: the dist's lockdefs.c calls `fprinf` (a typo); compilers that make implicit
    # function declarations an error (clang 16+, gcc 14+) can't build it, with cpanm either (PER-21)
    local $TODO = "Proc-PID-File-Fcntl 1.01 doesn't compile where implicit declarations are errors"
      unless implicit_decl_ok();
    $app->run_ok('install');
};

# https://github.com/miyagawa/Carmel/issues/109
# bead: a stale META.yml lists Net::SNMP::Util::OID.pm as a package; the snapshot must
# still be readable (by bead and by Carton) for the next install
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

sub implicit_decl_ok {
    my $dir = Path::Tiny->tempdir;
    $dir->child("t.c")->spew("int main(void) { foo(); return 0; }\n");
    system("cd $dir && cc -c t.c >/dev/null 2>&1") == 0;
}

done_testing;
