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
#
# Caravan::Test::Web->new(signed => 1) signs the author's CHECKSUMS as PAUSE does, with a key of its
# own (needs openssl(1): Caravan::Test::Web->can_sign). caravan checks this CPAN's archives against
# it with CARAVAN_TEST_PAUSE_KEY=$web->pause_key.
use strict;
use warnings;
use Archive::Tar;
use Digest::SHA ();
use MIME::Base64 ();
use IO::Compress::Gzip qw(gzip $GzipError);
use JSON::PP ();
use Path::Tiny ();

my $AUTHOR = 'CARAVANTEST';

sub new {
    my($class, %opt) = @_;
    my $self = bless { dir => Path::Tiny->tempdir, releases => [], signed => $opt{signed} }, $class;
    $self->new_key if $opt{signed};
    $self;
}

sub can_sign { my $v = `openssl version 2>&1`; $? == 0 && $v =~ /SSL/ }

# A new key, which signs the CHECKSUMS written from now on; pause_key names the latest
sub new_key {
    my $self = shift;
    $self->{key} = Path::Tiny->tempfile;
    system("openssl genrsa -out $self->{key} 2048 2>/dev/null") == 0 or die "openssl genrsa failed";
    my($n) = `openssl rsa -in $self->{key} -noout -modulus 2>/dev/null` =~ /Modulus=([0-9A-F]+)/ or die "openssl rsa failed";
    $self->{modulus} = $n;
}

sub _fingerprint { uc Digest::SHA::sha1_hex($_[0]{modulus}) }
sub pause_key { join " ", $_[0]->_fingerprint, $_[0]{modulus} }

# $text clear-signed as PAUSE does (RFC 4880): a v4 RSA/SHA-512 signature made at $time
sub clear_sign {
    my($self, $text, $time) = @_;
    my $hashed = pack("C C C H40", 22, 33, 4, $self->_fingerprint) . pack("C C N", 5, 2, $time);
    my $head = pack("C C C C n", 4, 1, 1, 10, length $hashed) . $hashed;
    (my $canon = $text) =~ s/\n\z//;
    $canon =~ s/[ \t]*\n/\r\n/g;
    my($in, $out) = (Path::Tiny->tempfile, Path::Tiny->tempfile);
    $in->spew_raw($canon . $head . pack("C C N", 4, 0xff, length $head));
    system("openssl", "dgst", "-sha512", "-sign", "$self->{key}", "-out", "$out", "$in") == 0 or die "openssl dgst failed";
    my $sig = $out->slurp_raw;
    # its length in bits, without the leading zeros
    $sig =~ s/\A\0+//;
    my $bits = 8 * length($sig) - 8 + length sprintf "%b", ord $sig;
    my $body = $head . pack("n", 0) . substr(Digest::SHA::sha512($in->slurp_raw), 0, 2) . pack("n", $bits) . $sig;
    my $armor = MIME::Base64::encode(pack("C n", 0x89, length $body) . $body);
    "0&&<<''; # this PGP-signed message is also valid perl\n-----BEGIN PGP SIGNED MESSAGE-----\nHash: SHA512\n\n"
        . "$text-----BEGIN PGP SIGNATURE-----\n\n$armor-----END PGP SIGNATURE-----\n";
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
# others of CPAN's archive chain); date => ISO 8601 its upload date on MetaCPAN, and
# metacpan_sha256 => HEX its hash there (default: the archive's)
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
    my $archive;
    for my $host (@{ $opt{hosts} || ['cpan.metacpan.org'] }) {
        my $file = $self->{dir}->child("$host/authors/id/$path");
        $file->parent->mkpath;
        $archive ? $archive->copy($file) : $tar->write("$file", COMPRESS_GZIP) || die $tar->error;
        $archive ||= $file;
    }
    my $sha256 = Digest::SHA->new(256)->addfile("$archive", "b")->hexdigest;

    # MetaCPAN's release API: its date and what it depends on
    unless ($opt{undated}) {
        my @deps = map +{ module => $_, phase => 'runtime', relationship => 'requires', version => $requires->{$_} }, sort keys %$requires;
        my $api = $self->{dir}->child("fastapi.metacpan.org/v1/release/$AUTHOR/$name-$version");
        $api->parent->mkpath;
        $api->spew(JSON::PP->new->encode({ release => { name => "$name-$version", author => $AUTHOR, date => $opt{date} || '2010-01-01T00:00:00', dependency => \@deps,
            archive => "$name-$version.tar.gz", checksum_sha256 => $opt{metacpan_sha256} || $sha256 } }));
    }

    push @{$self->{releases}}, [ $pkg, $version, $path ], map [ $_, $more{$_}, $path ], sort keys %more;
    $self->_index;
    if ($opt{checksums}) {
        $self->{checksums}{"$name-$version.tar.gz"} = { mtime => $opt{checksums}, sha256 => $sha256 };
        $self->write_checksums;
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

sub checksums_file { $_[0]{dir}->child("www.cpan.org/authors/id/C/CA/$AUTHOR/CHECKSUMS") }

# the author's CHECKSUMS on www.cpan.org, clear-signed as PAUSE writes it; time => EPOCH when
# it's signed, dir => A/AU/AUTHOR whose directory it says it's for
sub write_checksums {
    my($self, %opt) = @_;
    my $c = $self->{checksums} || {};
    my $dir = $opt{dir} || "C/CA/$AUTHOR";
    my $body = join "", map "  '$_' => {\n    'cpan_path' => '$dir',\n    'mtime' => '$c->{$_}{mtime}',\n    'sha256' => '$c->{$_}{sha256}',\n    'size' => 100\n  },\n", sort keys %$c;
    my $f = $self->checksums_file;
    $f->parent->mkpath;
    return $f->spew($self->clear_sign("# CHECKSUMS file written by a test\n\$cksum = {\n$body};\n__END__\n", $opt{time} || 1767225600)) if $self->{signed};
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
