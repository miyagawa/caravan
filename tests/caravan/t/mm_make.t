# caravan: Makefile.PL runs with MAKE=gmake or gnumake (mm-make) when that's the same GNU make
# as `make`, so MakeMaker doesn't run `make -v` to find out what it is. Only Makefile.PL gets
# it. A different make by that name isn't used, the user's MAKE stays, and
# CARAVAN_DISABLE=mm-make sets nothing.
use strict;
use Test::More;
use Config;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

plan skip_all => "Unix only" if $^O eq 'MSWin32';
# a build has the perl's directory first in PATH, ahead of the makes below
plan skip_all => "a make next to the perl" if grep { -e Path::Tiny::path($^X)->sibling($_) } qw(make gmake gnumake);
plan skip_all => "perl's make is $Config{make}" unless $Config{make} eq 'make';
my ($real) = grep { -x } map { "$_/make" } split /:/, $ENV{PATH};
plan skip_all => "no GNU make" unless $real && `$real -v` =~ /^GNU Make /;

delete local @ENV{qw(MAKE MAKEFLAGS PERL_CPANM_OPT PERL_MM_OPT PERL_MB_OPT CARAVAN_DISABLE)};
local $ENV{CARAVAN_NO_AUDIT} = 1;

my $fixtures = Path::Tiny->tempdir;
my $record = $fixtures->child('record');
my $asked = $fixtures->child('asked');
local $ENV{CARAVAN_TEST_MM_MAKE_RECORD} = "$record";

# make, gmake and gnumake first in PATH. Each logs its -v; a `version` of its own is what it
# prints for -v, and `missing` ones say they aren't GNU make, as the machine may have them too
sub makes {
    my %version = @_;
    my $bin = Path::Tiny->tempdir;
    for my $name (qw(make gmake gnumake)) {
        my $v = exists $version{$name} ? $version{$name} : 'not here';
        my $print = defined $v ? qq{echo "$v"; exit 0} : qq{exec $real -v};
        $bin->child($name)->spew(qq{#!/bin/sh\nif [ "\$*" = -v ]; then echo $name >> "$asked"; $print; fi\nexec $real "\$@"\n});
        $bin->child($name)->chmod(0755);
    }
    return $bin;
}

# A dist with a directory of its own Makefile.PL, which make runs through $(MAKE)
my $build = $fixtures->child('build/Caravan-Test-MMMake-1');
$build->child($_)->mkpath for 'lib/Caravan/Test', 'Sub/lib', 't';
$build->child('lib/Caravan/Test/MMMake.pm')->spew(qq{package Caravan::Test::MMMake;\nour \$VERSION = "1";\n1;\n});
$build->child('Sub/lib/Sub.pm')->spew(qq{package Caravan::Test::MMMake::Sub;\nour \$VERSION = "1";\n1;\n});
$build->child('Sub/Makefile.PL')->spew(qq{use ExtUtils::MakeMaker;\nWriteMakefile(NAME => "Caravan::Test::MMMake::Sub", VERSION => 1);\n});
$build->child('Makefile.PL')->spew(<<'PL');
use ExtUtils::MakeMaker;
sub note { open my $fh, '>>', $ENV{CARAVAN_TEST_MM_MAKE_RECORD} or die $!; print $fh "$_[0]=", ($ENV{MAKE} // 'unset'), "\n" }
note('configure');
WriteMakefile(NAME => "Caravan::Test::MMMake", VERSION_FROM => "lib/Caravan/Test/MMMake.pm");
sub MY::postamble { <<'MAKE' }
pure_all ::
	@echo "build=$${MAKE-unset}" >> "$$CARAVAN_TEST_MM_MAKE_RECORD"
MAKE
PL
$build->child('t/env.t')->spew(<<'PL');
print "1..1\nok 1\n";
open my $fh, '>>', $ENV{CARAVAN_TEST_MM_MAKE_RECORD} or die $!;
print $fh "test=", ($ENV{MAKE} // 'unset'), "\n";
PL
my $tarball = $fixtures->child('Caravan-Test-MMMake-1.tar.gz');
system("tar", "-C", $fixtures->child('build'), "-czf", $tarball, "Caravan-Test-MMMake-1") == 0 or die "tar: $?";

# a fresh install of the dist: the MAKE each step saw, the Makefiles' MAKE, and each -v run
sub install {
    my $bin = shift;
    local $ENV{PATH} = "$bin:$ENV{PATH}";
    $_->remove for $record, $asked;
    my $app = cli(clean => 1);
    $app->run_ok("lib", "install", "--test", "-L", $fixtures->child("lib" . ++$main::n), "$tarball");
    # each step's MAKE, or all of them if a step that ran more than once saw different ones
    my (%values, %seen);
    /^(\w+)=(.*)$/ and $values{$1}{$2} = 1 for $record->lines({ chomp => 1 });
    $seen{$_} = join ' ', sort keys %{ $values{$_} } for keys %values;
    $seen{asked} = join ' ', sort(-e $asked ? $asked->lines({ chomp => 1 }) : ());
    my %env = $app->_env;
    my %makefile;
    Path::Tiny::path($env{CARAVAN_HOME})->visit(sub {
        $makefile{ $1 ? 'sub' : 'top' } = $_[0] if $_[0] =~ m{/Caravan-Test-MMMake-1/(Sub/)?Makefile$};
    }, { recurse => 1 });
    ($seen{$_}) = $makefile{$_} ? $makefile{$_}->slurp =~ /^MAKE = (.*)$/m : () for qw(top sub);
    return \%seen;
}

for my $name (qw(gmake gnumake)) {
    subtest "$name is the same make" => sub {
        my $seen = install(makes(make => undef, $name => undef));
        is $seen->{configure}, $name, "Makefile.PL has MAKE=$name" or diag explain $seen;
        is $seen->{$_}, 'unset', "the $_ step has no MAKE" for qw(build test);
        is $seen->{$_}, $name, "the $_ Makefile's MAKE" for qw(top sub);
        is $seen->{asked}, $name eq 'gmake' ? 'gmake make' : 'gmake gnumake make', "each -v ran once, for Caravan" or diag explain $seen;
    };
}

subtest 'gmake is another version: gnumake' => sub {
    my $seen = install(makes(make => undef, gmake => 'GNU Make 99.1', gnumake => undef));
    is $seen->{configure}, 'gnumake' or diag explain $seen;
};

subtest 'no other name for the same make' => sub {
    my $seen = install(makes(make => undef, gmake => 'GNU Make 99.1'));
    is $seen->{configure}, 'unset', "Makefile.PL has no MAKE" or diag explain $seen;
    is $seen->{top}, 'make', "the Makefile's MAKE";
};

subtest 'make is not GNU make' => sub {
    my $seen = install(makes(make => 'some make', gmake => 'some make'));
    is $seen->{configure}, 'unset' or diag explain $seen;
};

subtest "the user's MAKE stays" => sub {
    local $ENV{MAKE} = 'make';
    my $seen = install(makes(make => undef, gmake => undef));
    is $seen->{configure}, 'make' or diag explain $seen;
};

subtest 'CARAVAN_DISABLE=mm-make' => sub {
    local $ENV{CARAVAN_DISABLE} = 'mm-make';
    my $seen = install(makes(make => undef, gmake => undef));
    is $seen->{configure}, 'unset' or diag explain $seen;
    is $seen->{top}, 'make', "the Makefile's MAKE";
};

done_testing;
