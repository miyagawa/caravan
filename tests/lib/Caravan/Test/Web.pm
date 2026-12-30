package Caravan::Test::Web;
# A directory standing in for CPAN and the services caravan asks about releases: a mirror
# (cpan.metacpan.org/, with 02packages), MetaCPAN's release API (fastapi.metacpan.org/v1/release/)
# with its search (fastapi.metacpan.org/v1/release/_search: the developer releases) and
# cpanmetadb's history (cpanmetadb.plackperl.org/v1.0/history/). caravan reads it in place of
# the real ones with CARAVAN_TEST_WEB=DIR (each host a subdirectory), and CPAN's archive hosts
# (www.cpan.org, cpan.metacpan.org, backpan.perl.org) serve their own authors/id.
#
#   my $web = Caravan::Test::Web->new;
#   $web->release('Caravan-Test-Ceiling', '1.0');
#   $web->release('Caravan-Test-Ceiling', '2.0', perl => '5.999');
#   local $ENV{CARAVAN_TEST_WEB} = $web->dir;
#   ... mirror $web->mirror ...
use strict;
use warnings;
use Archive::Tar;
use IO::Compress::Gzip qw(gzip $GzipError);
use JSON::PP ();
use Path::Tiny ();

my $AUTHOR = 'CARAVANTEST';

sub new {
    my $class = shift;
    bless { dir => Path::Tiny->tempdir, releases => [] }, $class;
}

sub dir { "$_[0]{dir}" }
sub mirror { "file://$_[0]{dir}/cpan.metacpan.org" }

# Name-VERSION.tar.gz by CARAVANTEST, its module at VERSION; perl => V makes it require perl V;
# date => 'YYYY-MM-DDTHH:MM:SS' is its date on MetaCPAN (default 2010-01-01); undated => 1
# leaves it out of MetaCPAN's release API, as a fresh upload MetaCPAN hasn't indexed yet (on
# the mirror and in the history, with no date); checksums => 'YYYY-MM-DD' lists it in the
# author's CHECKSUMS on www.cpan.org with that mtime; packages => { Pkg => V }
# adds more packages to it (lib/Pkg.pm), files => { 'lib/X.pm' => TEXT } files of its own
# (in place of the module's, or more, none of them indexed), requires => { Module => V }
# runtime requirements, test_requires => { Module => V } what its tests require,
# configure_requires => { Module => V } what its META needs to configure, makefile => TEXT its
# Makefile.PL; abstract => TEXT,
# resources => { homepage => URL, ... } and optional_features => { NAME => {...} } go into its META;
# pod => 1 gives the module POD, so a build with man pages makes one; static => 1 opts in to
# static install (x_static_install); dynamic => 1 sets dynamic_config, so what its Makefile.PL
# requires counts; hosts => [...] the CPAN hosts whose authors/id has the
# archive (default cpan.metacpan.org, the mirror; www.cpan.org and backpan.perl.org are the
# others of CPAN's archive chain)
sub release {
    my($self, $name, $version, %opt) = @_;
    (my $pkg = $name) =~ s/-/::/g;
    (my $pm = "lib/$pkg.pm") =~ s{::}{/}g;
    my $path = join "/", substr($AUTHOR, 0, 1), substr($AUTHOR, 0, 2), $AUTHOR, "$name-$version.tar.gz";
    my $requires = { %{ $opt{requires} || {} }, $opt{perl} ? (perl => $opt{perl}) : () };
    my $meta = {
        name => $name, version => $version, abstract => $opt{abstract} || 'test', author => ['test'], license => ['perl_5'],
        $opt{resources} ? (resources => $opt{resources}) : (),
        $opt{optional_features} ? (optional_features => $opt{optional_features}) : (),
        dynamic_config => $opt{dynamic} ? 1 : 0, release_status => 'stable',
        'meta-spec' => { version => 2 },
        prereqs => { runtime => { requires => $requires }, $opt{configure_requires} ? (configure => { requires => $opt{configure_requires} }) : (), $opt{test_requires} ? (test => { requires => $opt{test_requires} }) : () },
        $opt{static} ? (x_static_install => 1) : (),
    };
    my $tar = Archive::Tar->new;
    $tar->add_data("$name-$version/META.json", JSON::PP->new->canonical->encode($meta));
    $tar->add_data("$name-$version/Makefile.PL", $opt{makefile} || qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "$pkg", VERSION => "$version");\n});
    my $pod = $opt{pod} ? qq{\n__END__\n\n=head1 NAME\n\n$pkg - test\n\n=cut\n} : "";
    my %files = ($pm => qq{package $pkg;\nour \$VERSION = "$version";\n1;\n$pod});
    my %more = %{ $opt{packages} || {} };
    for my $p (sort keys %more) {
        (my $f = "lib/$p.pm") =~ s{::}{/}g;
        $files{$f} = qq{package $p;\nour \$VERSION = "$more{$p}";\n1;\n};
    }
    %files = (%files, %{ $opt{files} || {} });
    $tar->add_data("$name-$version/$_", $files{$_}) for sort keys %files;
    for my $host (@{ $opt{hosts} || ['cpan.metacpan.org'] }) {
        my $file = $self->{dir}->child("$host/authors/id/$path");
        $file->parent->mkpath;
        $tar->write("$file", COMPRESS_GZIP) or die $tar->error;
    }

    # MetaCPAN's release API: its date and what it depends on
    unless ($opt{undated}) {
        my @deps = map +{ module => $_, phase => 'runtime', relationship => 'requires', version => $requires->{$_} }, sort keys %$requires;
        my $api = $self->{dir}->child("fastapi.metacpan.org/v1/release/$AUTHOR/$name-$version");
        $api->parent->mkpath;
        $api->spew(JSON::PP->new->encode({ release => { name => "$name-$version", author => $AUTHOR, date => $opt{date} || '2010-01-01T00:00:00', dependency => \@deps } }));
    }

    push @{$self->{releases}}, [ $pkg, $version, $path ], map [ $_, $more{$_}, $path ], sort keys %more;
    $self->_index;
    if ($opt{checksums}) {
        $self->{checksums}{"$name-$version.tar.gz"} = $opt{checksums};
        $self->_checksums;
    }
    $path;
}

# A developer release on MetaCPAN only (not on the mirror): what its release search answers
# for any query. $version as the release names it (1.1_01, 1.1-TRIAL); date => ISO 8601
sub dev_release {
    my($self, $name, $version, %opt) = @_;
    (my $plain = $version) =~ s/-TRIAL$//;
    push @{$self->{dev}}, { _source => {
        distribution => $name, name => "$name-$version", version => $plain, author => $AUTHOR,
        date => $opt{date} || '2010-01-01T00:00:00',
    } };
    my $f = $self->{dir}->child('fastapi.metacpan.org/v1/release/_search');
    $f->parent->mkpath;
    $f->spew(JSON::PP->new->encode({ hits => { hits => $self->{dev}, total => scalar @{$self->{dev}} } }));
}

# the author's CHECKSUMS on www.cpan.org, clear-signed as PAUSE writes it
sub _checksums {
    my $self = shift;
    my $c = $self->{checksums};
    my $body = join "", map "  '$_' => {\n    'cpan_path' => 'C/CA/$AUTHOR',\n    'mtime' => '$c->{$_}',\n    'size' => 100\n  },\n", sort keys %$c;
    my $f = $self->{dir}->child("www.cpan.org/authors/id/C/CA/$AUTHOR/CHECKSUMS");
    $f->parent->mkpath;
    $f->spew("0&&<<''; # this PGP-signed message is also valid perl\n-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n\n"
        . "# CHECKSUMS file written by a test\n\$cksum = {\n$body};\n__END__\n-----BEGIN PGP SIGNATURE-----\n\nAAAA\n-----END PGP SIGNATURE-----\n");
}

# MetaCPAN can't be reached: its host's directory is a file, which can't be read from
sub metacpan_down {
    my $self = shift;
    my $d = $self->{dir}->child('fastapi.metacpan.org');
    $d->remove_tree;
    $d->spew('');
}

# cpanmetadb's history (every release) and the mirror's 02packages (the newest)
sub _index {
    my $self = shift;
    my(%history, %latest);
    for my $r (@{$self->{releases}}) {
        my($pkg, $version, $path) = @$r;
        $history{$pkg} .= "$pkg $version $path\n";
        $latest{$pkg} = $r;
    }
    for my $pkg (keys %history) {
        my $f = $self->{dir}->child("cpanmetadb.plackperl.org/v1.0/history/$pkg");
        $f->parent->mkpath;
        $f->spew($history{$pkg});
    }
    my $rows = join "", map { sprintf "%-40s %s  %s\n", @{$latest{$_}} } sort keys %latest;
    my $text = "File: 02packages.details.txt\nLine-Count: " . (keys %latest) . "\n\n$rows";
    for my $dir ('cpan.metacpan.org', $self->{public_index} ? 'public/cpan.metacpan.org' : ()) {
        $self->{dir}->child("$dir/modules")->mkpath;
        gzip \$text => $self->{dir}->child("$dir/modules/02packages.details.txt.gz")->stringify or die $GzipError;
    }
}

# Public CPAN's 02packages (https://cpan.metacpan.org/modules/, read from public/) lists the
# releases too, as the mirror's does: what a project with no mirror or index looks a module's
# latest release up in
sub public_index {
    my $self = shift;
    $self->{public_index} = 1;
    $self->_index;
}

1;
